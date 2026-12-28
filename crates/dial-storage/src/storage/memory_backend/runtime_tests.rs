use crate::config::{paths::Layout, types::Config};
use std::fs;

use super::test_support::{FakeRunner, authority};
use super::*;

fn semantic_runtime(
    dir: &std::path::Path,
    retain_role: Option<&'static str>,
) -> (Arc<MemoryRuntime>, MemoryAuthority) {
    semantic_runtime_configured(dir, retain_role, |_| {})
}

fn semantic_runtime_configured(
    dir: &std::path::Path,
    retain_role: Option<&'static str>,
    configure: impl FnOnce(&mut MemoryConfig),
) -> (Arc<MemoryRuntime>, MemoryAuthority) {
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let layout = Layout::with_user_dir(&project, dir.join("home")).unwrap();
    let mut config = MemoryConfig {
        backend: MemoryBackendId::Semantic,
        ..MemoryConfig::default()
    };
    config.semantic.embedding = crate::config::memory_backend::EmbeddingMode::Off;
    // Auto-retain is opt-in; these tests exercise it.
    config.semantic.auto_retain = true;
    configure(&mut config);
    let scope = bank_scope(&layout, &config);
    let authority = authority("session-a");
    let runtime = MemoryRuntime::with_scope(
        &layout,
        &config,
        authority.clone(),
        scope,
        None,
        Ok(None),
        retain_role,
    )
    .unwrap();
    assert!(runtime.open_error().is_none(), "{:?}", runtime.open_error());
    (runtime, authority)
}

fn pair(prompt: &str, answer: &str) -> [Value; 2] {
    [
        json!({"role":"user","content":prompt}),
        json!({"role":"assistant","content":answer}),
    ]
}

#[test]
fn idle_memory_has_no_maintenance_work_after_observations_are_drained() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), None);
    let mut runner = FakeRunner::new("{}");
    assert!(!runtime.maintenance_due(&auth).unwrap());
    runtime
        .observe_owned(
            &auth,
            pair("Inspect the project", "No durable facts.").to_vec(),
        )
        .unwrap();
    assert!(runtime.maintenance_due(&auth).unwrap());
    runtime.maintain(&auth, &mut runner).unwrap();
    assert!(!runtime.maintenance_due(&auth).unwrap());
    assert!(!runtime.maintenance_due(&auth).unwrap());
}

#[test]
fn fact_refs_parse_both_banks_and_reject_garbage() {
    assert_eq!(
        FactRef::parse("12").unwrap(),
        FactRef {
            global: false,
            id: 12
        }
    );
    assert_eq!(
        FactRef::parse("user:3").unwrap(),
        FactRef {
            global: true,
            id: 3
        }
    );
    assert_eq!(FactRef::parse("user:3").unwrap().render(), "user:3");
    for bad in ["", "user:", "x", "0", "-1", "user:abc"] {
        assert!(FactRef::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn semantic_save_scope_is_not_inferred_from_fact_text() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    for (command, scope, text) in [
        ("save", "project", "--global is a literal flag"),
        ("save-global", "global", "Prefer concise reviews"),
    ] {
        let saved = runtime
            .command(&auth, &format!("{command} {text}"), &mut runner)
            .unwrap();
        assert_eq!(saved["scope"], scope);
        let view = runtime.command(&auth, "view", &mut runner).unwrap();
        let bank = view["view"]["banks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|bank| bank["scope"] == scope)
            .unwrap();
        assert_eq!(bank["facts"][0]["content"], text);
    }
}

#[test]
fn every_user_message_recalls_only_facts_not_already_shown() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    runtime
        .command(
            &auth,
            "save the deploy vault token rotates monthly",
            &mut runner,
        )
        .unwrap();
    let first = runtime
        .prepare_prompt(&auth, "how does the deploy vault work?", &mut runner)
        .unwrap()
        .unwrap();
    let context = first.context.clone().unwrap();
    assert!(context.contains("vault token rotates"), "{context}");
    let listed = runtime.command(&auth, "view", &mut runner).unwrap();
    assert!(listed["view"]["banks"][0]["facts"][0]["automaticRecall"].is_null());
    assert!(first.commit(&auth));
    let listed = runtime.command(&auth, "view", &mut runner).unwrap();
    let fact = &listed["view"]["banks"][0]["facts"][0];
    assert_eq!(
        fact["automaticRecall"],
        json!({"rank": 1, "terms": ["deploy", "vault"]})
    );
    let searched = runtime
        .command(&auth, "search deploy", &mut runner)
        .unwrap();
    assert_eq!(
        searched["items"][0]["automaticRecall"],
        fact["automaticRecall"]
    );
    runtime
        .command(
            &auth,
            "save the deploy pipeline uses blue green slots",
            &mut runner,
        )
        .unwrap();
    // A later message is queried again; only the fact not shown yet is attached.
    let second = runtime
        .prepare_prompt(&auth, "remind me about the deploy setup", &mut runner)
        .unwrap()
        .unwrap();
    let context = second.context.clone().unwrap();
    assert!(context.contains("blue green"), "{context}");
    assert!(!context.contains("vault token"), "{context}");
    assert!(second.commit(&auth));
    // Nothing new is relevant: no block is attached, and nothing cached is re-appended.
    let third = runtime
        .prepare_prompt(&auth, "anything else about deploy?", &mut runner)
        .unwrap()
        .unwrap();
    assert!(third.context.is_none());
    assert!(third.commit(&auth));
    // The identical message is not re-queried.
    assert!(
        runtime
            .prepare_prompt(&auth, "anything else about deploy?", &mut runner)
            .unwrap()
            .is_none()
    );
    // A new session branch starts with nothing shown.
    let other = authority("session-b");
    runtime.bind(other.clone());
    let fresh = runtime
        .prepare_prompt(&other, "how does the deploy vault work?", &mut runner)
        .unwrap()
        .unwrap();
    assert!(fresh.context.unwrap().contains("vault token"));
}

#[test]
fn clear_resets_shown_facts_and_keeps_the_user_bank() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    let saved = runtime
        .execute_tool(
            &auth,
            &json!({"action":"retain","items":[
                {"content":"the build cache lives in target dir"},
                {"content":"the user prefers terse build answers","scope":"global"}
            ]}),
            &mut runner,
        )
        .unwrap();
    assert_eq!(saved["results"][0]["ref"], "1");
    assert_eq!(saved["results"][1]["ref"], "user:1");
    let recalled = runtime
        .execute_tool(
            &auth,
            &json!({"action":"recall","query":"build"}),
            &mut runner,
        )
        .unwrap();
    let refs: Vec<&str> = recalled["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["ref"].as_str().unwrap())
        .collect();
    assert_eq!(refs, vec!["1", "user:1"]);
    let prepared = runtime
        .prepare_prompt(&auth, "where is the build cache?", &mut runner)
        .unwrap()
        .unwrap();
    assert!(prepared.context.is_some());
    assert!(prepared.commit(&auth));
    let cleared = runtime.command(&auth, "clear", &mut runner).unwrap();
    assert_eq!(cleared["bank"], "project");
    assert_eq!(cleared["forgotten"], 1);
    let status = runtime.command(&auth, "status", &mut runner).unwrap();
    assert_eq!(status["facts"], 0);
    assert_eq!(status["userFacts"], 1);
    // Clearing reset the shown set: the surviving user-wide fact is attached again.
    let again = runtime
        .prepare_prompt(&auth, "where is the build cache?", &mut runner)
        .unwrap()
        .unwrap();
    assert!(again.context.unwrap().contains("terse build answers"));
    let cleared = runtime.command(&auth, "clear user", &mut runner).unwrap();
    assert_eq!(cleared["bank"], "user");
    let status = runtime.command(&auth, "status", &mut runner).unwrap();
    assert_eq!(status["userFacts"], 0);
    assert!(
        runtime
            .command(&auth, "clear everything", &mut runner)
            .is_err()
    );
}

#[test]
fn project_search_is_scoped_bounded_and_authority_checked() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), None);
    let mut runner = FakeRunner::new("{}");
    runtime
        .execute_tool(
            &auth,
            &json!({"action":"retain","items":[
                {"content":"project parser pins a lexer"},
                {"content":"global parser runtime preference","scope":"global"}
            ]}),
            &mut runner,
        )
        .unwrap();
    let root = &runtime.layout.project_root;
    let project = runtime
        .search_project(&auth, root, "parser", 8, 4096)
        .unwrap();
    assert_eq!(project["mode"], "lexical");
    assert_eq!(project["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        project["items"][0]["content"],
        "project parser pins a lexer"
    );
    assert_eq!(project["items"][0]["scope"], "project");
    let bounded = runtime
        .search_project(&auth, root, "parser", 8, 65)
        .unwrap();
    assert_eq!(bounded["truncated"], true);
    assert_eq!(bounded["items"], json!([]));
    assert!(
        runtime
            .search_project(&auth, dir.path(), "parser", 8, 4096)
            .is_err()
    );
    let mut stale = auth;
    stale.revision = "stale".into();
    assert!(
        runtime
            .search_project(&stale, root, "parser", 8, 4096)
            .is_err()
    );
}

#[test]
fn bank_qualified_refs_target_the_right_bank() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    runtime
        .execute_tool(
            &auth,
            &json!({"action":"retain","items":[
                {"content":"project fact about the parser"},
                {"content":"user fact about the parser","scope":"global"}
            ]}),
            &mut runner,
        )
        .unwrap();
    // Both banks number from 1; `user:1` must never touch project fact 1.
    runtime
        .command(&auth, "forget user:1 1", &mut runner)
        .unwrap();
    let status = runtime.command(&auth, "status", &mut runner).unwrap();
    assert_eq!(
        (status["facts"].clone(), status["userFacts"].clone()),
        (json!(1), json!(0))
    );
    let history = runtime
        .command(&auth, "history user:1", &mut runner)
        .unwrap();
    assert_eq!(history["history"][0]["action"], "forget");
    let updated = runtime
        .command(
            &auth,
            "update 1 1 project fact about the lexer",
            &mut runner,
        )
        .unwrap();
    assert_eq!(updated["revision"], 2);
    // The model's correction tools take provenance's id, scope and revision arguments.
    let actions = runtime.actions();
    assert!(actions.contains(&"update") && actions.contains(&"forget"));
    let stale = runtime.execute_tool(
        &auth,
        &json!({"action":"forget","id":1,"scope":"project","expected_revision":1}),
        &mut runner,
    );
    assert!(stale.is_err(), "a stale revision must not forget");
    runtime
        .execute_tool(
            &auth,
            &json!({"action":"update","id":1,"scope":"project","expected_revision":2,"content":"project fact about the tokenizer"}),
            &mut runner,
        )
        .unwrap();
    runtime
        .execute_tool(
            &auth,
            &json!({"action":"forget","id":1,"scope":"project","expected_revision":3}),
            &mut runner,
        )
        .unwrap();
    let status = runtime.command(&auth, "status", &mut runner).unwrap();
    assert_eq!(status["facts"], 0);
    let help = runtime.command(&auth, "help", &mut runner).unwrap();
    let help = help["help"].to_string();
    assert!(
        help.contains("user:<n>") && help.contains("/memory clear user"),
        "{help}"
    );
}

#[test]
fn auto_retain_pauses_without_a_memory_role_but_recall_and_retain_work() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), None);
    let mut runner = FakeRunner::new(r#"{"facts":[{"content":"never stored","scope":"project"}]}"#);
    let messages: Vec<Value> = pair(
        "please remember that our staging database is called orchid",
        "Noted: staging is orchid.",
    )
    .into();
    runtime.observe_owned(&auth, messages).unwrap();
    runtime.maintain(&auth, &mut runner).unwrap();
    assert!(
        runner.systems.is_empty(),
        "no model call without the memory role"
    );
    let status = runtime.command(&auth, "status", &mut runner).unwrap();
    assert_eq!(status["autoRetain"], "paused");
    assert!(
        status["notes"]
            .to_string()
            .contains("assign the memory role (or the small role) in /roles"),
        "{status}"
    );
    runtime
        .execute_tool(
            &auth,
            &json!({"action":"retain","items":[{"content":"staging database is orchid"}]}),
            &mut runner,
        )
        .unwrap();
    let recalled = runtime
        .execute_tool(
            &auth,
            &json!({"action":"recall","query":"staging"}),
            &mut runner,
        )
        .unwrap();
    assert_eq!(recalled["items"].as_array().unwrap().len(), 1);
}

#[test]
fn auto_retain_uses_the_small_role_when_the_memory_role_is_unassigned() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("small"));
    let mut runner = FakeRunner::new(
        r#"{"facts":[{"content":"staging database is called orchid","scope":"project"}]}"#,
    );
    let messages: Vec<Value> = pair(
        "please remember that our staging database is called orchid",
        "Noted: staging is orchid.",
    )
    .into();
    runtime.observe_owned(&auth, messages).unwrap();
    runtime.maintain(&auth, &mut runner).unwrap();
    assert_eq!(runner.roles, ["small"], "extraction runs on the small role");
    let status = runtime.command(&auth, "status", &mut runner).unwrap();
    assert_eq!(status["autoRetain"], "on");
    assert!(
        status["notes"].to_string().contains("with the small role"),
        "{status}"
    );
    let recalled = runtime
        .execute_tool(
            &auth,
            &json!({"action":"recall","query":"staging orchid"}),
            &mut runner,
        )
        .unwrap();
    assert_eq!(recalled["items"].as_array().unwrap().len(), 1, "{recalled}");
}

#[test]
fn configured_auto_retain_role_prefers_memory_then_small_never_main() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let path = layout.config_files()[0].clone();
    let base = "model='local'\nprovider='mlx'\n[memory]\nbackend='semantic'\n";
    let small = "[model_roles.small]\nprovider='mlx'\nmodel='s'\n";
    let memory = "[model_roles.memory]\nprovider='mlx'\nmodel='m'\n";
    for (settings, expected) in [
        (base.to_owned(), None),
        (format!("{base}{small}"), Some("small")),
        (format!("{base}{small}{memory}"), Some("memory")),
    ] {
        fs::write(&path, &settings).unwrap();
        let config = Config::load(&layout, None).unwrap();
        assert_eq!(config.auto_retain_role(), expected, "{settings}");
    }
}

#[test]
fn view_lists_every_fact_per_bank_with_refs_and_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), None);
    let mut runner = FakeRunner::new("{}");
    runtime
        .execute_tool(
            &auth,
            &json!({"action":"retain","items":[
                {"content":"staging database is orchid"},
                {"content":"the user prefers terse answers","scope":"global"}
            ]}),
            &mut runner,
        )
        .unwrap();
    let view = runtime.command(&auth, "view", &mut runner).unwrap();
    let banks = view["view"]["banks"].as_array().unwrap();
    assert_eq!(banks.len(), 2, "{view}");
    assert_eq!(banks[0]["scope"], "project");
    assert_eq!(banks[0]["total"], 1);
    assert_eq!(banks[0]["truncated"], false);
    assert_eq!(
        banks[0]["facts"][0]["content"],
        "staging database is orchid"
    );
    assert_eq!(banks[0]["facts"][0]["revision"], 1);
    assert_eq!(banks[1]["scope"], "global");
    assert!(
        banks[1]["facts"][0]["ref"]
            .as_str()
            .unwrap()
            .starts_with("user:"),
        "{view}"
    );
    assert_eq!(view["view"]["autoRetain"]["state"], "paused");
    assert_eq!(view["view"]["autoRetain"]["pendingTurns"], 0);
    let user_only = runtime.command(&auth, "view user", &mut runner).unwrap();
    let banks = user_only["view"]["banks"].as_array().unwrap();
    assert_eq!(banks.len(), 1);
    assert_eq!(banks[0]["scope"], "global");
    let error = runtime
        .command(&auth, "view everything", &mut runner)
        .unwrap_err();
    assert!(format!("{error:#}").contains("Usage: /memory view [project|user]"));
}

#[test]
fn backlog_keeps_every_turn_across_turns_and_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new(r#"{"facts":[]}"#);
    let mut first: Vec<Value> = pair(
        "the first long question about the release checklist",
        "First answer.",
    )
    .into();
    runtime.observe_owned(&auth, first.clone()).unwrap();
    // Maintenance did not run; a second turn finishes on the same branch.
    first.extend(pair(
        "the second long question about the release checklist",
        "Second answer.",
    ));
    runtime.observe_owned(&auth, first).unwrap();
    // The user switches session before maintenance; that turn is not lost either.
    let other = authority("session-b");
    runtime.bind(other.clone());
    let second: Vec<Value> = pair(
        "a third long question in another session entirely",
        "Third answer.",
    )
    .into();
    runtime.observe_owned(&other, second.clone()).unwrap();
    runtime.maintain(&other, &mut runner).unwrap();
    assert_eq!(runner.systems.len(), 3, "every turn is extracted once");
    // Re-observing the same archive queues nothing new.
    runtime.observe_owned(&other, second).unwrap();
    runtime.maintain(&other, &mut runner).unwrap();
    assert_eq!(runner.systems.len(), 3);
}

#[test]
fn memory_setup_can_load_and_open_before_role_assignment() {
    use crate::storage::memory_backend::{MemoryAuthority, MemoryRuntime};
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let path = layout.config_files()[0].clone();
    let settings = "model='local'\nprovider='mlx'\n[memory]\nbackend='local'\n";
    fs::write(&path, settings).unwrap();
    let authority = MemoryAuthority {
        session_id: "setup-session".into(),
        branch_id: "main".into(),
        revision: "0".into(),
        task_depth: 0,
    };
    let config = Config::load(&layout, None).unwrap();
    let runtime = MemoryRuntime::open_configured(&layout, &config, authority.clone()).unwrap();
    assert_eq!(runtime.id(), config.memory.backend);
    assert!(
        runtime
            .open_error()
            .unwrap()
            .contains("assign the memory role")
    );
    let child = runtime
        .for_child(MemoryAuthority {
            task_depth: 1,
            ..authority.clone()
        })
        .unwrap();
    assert_eq!(child.open_error(), runtime.open_error());
    fs::write(
        &path,
        format!("{settings}[model_roles.memory]\nprovider='mlx'\nmodel='m'\n"),
    )
    .unwrap();
    let config = Config::load(&layout, None).unwrap();
    let runtime = MemoryRuntime::open_configured(&layout, &config, authority).unwrap();
    assert!(runtime.open_error().is_none(), "{:?}", runtime.open_error());
}

fn turn(role: &str, text: &str) -> Value {
    json!({"role": role, "content": text})
}

#[test]
fn identical_raw_prompt_requeries_only_when_its_effective_context_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    runtime
        .command(
            &auth,
            "save the deploy vault token rotates monthly",
            &mut runner,
        )
        .unwrap();
    runtime
        .observe_owned(
            &auth,
            vec![
                turn("user", "earlier question"),
                turn("assistant", "earlier answer"),
            ],
        )
        .unwrap();
    let first = runtime
        .prepare_prompt(&auth, "continue", &mut runner)
        .unwrap()
        .unwrap();
    assert!(first.commit(&auth));
    // Same raw words against the same effective query: nothing new to find.
    assert!(
        runtime
            .prepare_prompt(&auth, "continue", &mut runner)
            .unwrap()
            .is_none()
    );
    // Same raw words after the conversation moved on are a different question and are queried.
    runtime
        .observe_owned(
            &auth,
            vec![
                turn("user", "earlier question"),
                turn("assistant", "earlier answer"),
                turn("user", "deploy vault?"),
                turn("assistant", "it rotates monthly"),
            ],
        )
        .unwrap();
    assert!(
        runtime
            .prepare_prompt(&auth, "continue", &mut runner)
            .unwrap()
            .is_some()
    );
}

#[test]
fn later_semantic_continuation_can_recall_new_facts_about_the_same_subject() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), None);
    let mut runner = FakeRunner::new("{}");
    runtime
        .command(&auth, "save Router deadline reserves 80ms.", &mut runner)
        .unwrap();
    let mut history = pair("router deadline", "I'll inspect the timeout.").to_vec();
    runtime.observe_owned(&auth, history.clone()).unwrap();
    let first = runtime
        .prepare_prompt(&auth, "continue", &mut runner)
        .unwrap()
        .unwrap();
    assert!(first.context.as_deref().unwrap().contains("reserves 80ms"));
    assert!(first.commit(&auth));

    runtime
        .command(
            &auth,
            "save Router deadline excludes DNS resolution.",
            &mut runner,
        )
        .unwrap();
    assert!(
        runtime
            .prepare_prompt(&auth, "continue", &mut runner)
            .unwrap()
            .is_none()
    );

    history.extend(pair("continue", "I checked the resolver."));
    runtime.observe_owned(&auth, history).unwrap();
    let second = runtime
        .prepare_prompt(&auth, "continue", &mut runner)
        .unwrap()
        .unwrap();
    let context = second.context.as_deref().unwrap();
    assert!(context.contains("excludes DNS resolution"), "{context}");
    assert!(!context.contains("reserves 80ms"), "{context}");
    assert!(second.commit(&auth));
}

#[test]
fn semantic_automatic_recall_ranks_the_user_subject_at_the_candidate_limit() {
    let mut missed = Vec::new();
    let assistant =
        "The telemetry exporter sampler uses a queue, jitter, batches and a flush interval.";
    let oversized = "I reviewed the call graph and traced the error boundary. ".repeat(64);
    for (name, prior_subject, latest, answer) in [
        (
            "new subject",
            "telemetry exporter",
            "router deadline",
            assistant,
        ),
        (
            "inherited subject",
            "router deadline",
            "continue",
            assistant,
        ),
        (
            "oversized answer",
            "router deadline",
            "continue",
            oversized.as_str(),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (runtime, auth) = semantic_runtime_configured(dir.path(), None, |config| {
            config.semantic.recall_limit = 1;
        });
        let mut runner = FakeRunner::new("{}");
        for fact in [
            "save The router deadline includes an 80ms connection reserve.",
            "save The telemetry exporter sampler uses a queue, jitter, batches and a flush interval.",
        ] {
            runtime.command(&auth, fact, &mut runner).unwrap();
        }
        let mut history = pair(prior_subject, answer).to_vec();
        if name == "inherited subject" {
            history[0]["content"] = json!([
                {"type": "text", "text": prior_subject},
                {"type": "image", "source": {"type": "url", "url": "https://example.invalid/router.png"}}
            ]);
            history.push(
                json!({"role": "user", "content": assistant, "dial_worker_result": "worker-1"}),
            );
        }
        runtime.observe_owned(&auth, history.clone()).unwrap();
        let prompt = runtime
            .prepare_prompt(&auth, latest, &mut runner)
            .unwrap()
            .and_then(|prepared| prepared.context);
        history.push(turn("user", latest));
        let compacted = runtime
            .compaction_context(&auth, &history, &mut runner)
            .unwrap();
        for (surface, context) in [("prompt", prompt), ("compaction", compacted)] {
            if !context.as_deref().is_some_and(|text| {
                text.contains("80ms connection reserve") && !text.contains("telemetry exporter")
            }) {
                missed.push(format!("{name}, {surface}: {context:?}"));
            }
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn compaction_rebinds_the_history_generation_and_reattaches_compacted_away_facts() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    runtime
        .command(
            &auth,
            "save the deploy vault token rotates monthly",
            &mut runner,
        )
        .unwrap();
    let question = "how does the deploy vault work?";
    let first = runtime
        .prepare_prompt(&auth, question, &mut runner)
        .unwrap()
        .unwrap();
    assert!(first.context.as_deref().unwrap().contains("vault token"));
    assert!(first.commit(&auth));
    // While the fact is still in visible context, the identical question attaches nothing again.
    assert!(
        runtime
            .prepare_prompt(&auth, question, &mut runner)
            .unwrap()
            .is_none()
    );
    // Compaction advances the provider history generation, which memory_authority embeds in the
    // branch id. Rebinding to that branch resets the shown set, so the fact is attached again.
    let compacted = MemoryAuthority {
        branch_id: format!("{}:history:1", auth.session_id),
        ..auth.clone()
    };
    runtime.bind(compacted.clone());
    let again = runtime
        .prepare_prompt(&compacted, question, &mut runner)
        .unwrap()
        .unwrap();
    assert!(again.context.as_deref().unwrap().contains("vault token"));
    assert!(again.commit(&compacted));
    // The pre-compaction authority is stale and cannot publish or query into the new generation.
    assert!(
        runtime
            .prepare_prompt(&auth, question, &mut runner)
            .is_err()
    );
}

#[test]
fn rewind_rebinds_the_history_generation_and_reattaches_removed_facts() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    runtime
        .command(
            &auth,
            "save the deploy vault token rotates monthly",
            &mut runner,
        )
        .unwrap();
    let question = "how does the deploy vault work?";
    let first = runtime
        .prepare_prompt(&auth, question, &mut runner)
        .unwrap()
        .unwrap();
    assert!(first.context.as_deref().unwrap().contains("vault token"));
    assert!(first.commit(&auth));
    // While the fact is still in visible context, the identical question attaches nothing again.
    assert!(
        runtime
            .prepare_prompt(&auth, question, &mut runner)
            .unwrap()
            .is_none()
    );
    // A real rewind mints history generation 2 (see `session.rewind`); the removed turn no longer
    // shows its fact, so rebinding to the new branch must attach it again.
    let rewound = MemoryAuthority {
        branch_id: format!("{}:history:2", auth.session_id),
        ..auth.clone()
    };
    runtime.bind(rewound.clone());
    let again = runtime
        .prepare_prompt(&rewound, question, &mut runner)
        .unwrap()
        .unwrap();
    assert!(again.context.as_deref().unwrap().contains("vault token"));
    assert!(again.commit(&rewound));
    // The pre-rewind authority is stale and cannot publish or query into the rewound generation.
    assert!(
        runtime
            .prepare_prompt(&auth, question, &mut runner)
            .is_err()
    );
}

#[test]
fn automatic_recall_filters_incidental_words_and_old_assistant_subjects() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, auth) = semantic_runtime(dir.path(), Some("memory"));
    let mut runner = FakeRunner::new("{}");
    runtime
        .command(
            &auth,
            "save Image generation context is scoped to a session.",
            &mut runner,
        )
        .unwrap();
    runtime
        .observe_owned(
            &auth,
            vec![
                turn("user", "image generation"),
                turn("assistant", "Image generation uses session context."),
            ],
        )
        .unwrap();
    for query in [
        "from your current session did you see or put anything in your context that would be better if collapsed",
        "fix the router deadline",
    ] {
        let recalled = runtime
            .prepare_prompt(&auth, query, &mut runner)
            .unwrap()
            .unwrap();
        assert!(
            recalled.context.is_none(),
            "{query}: {:?}",
            recalled.context
        );
        assert!(recalled.commit(&auth));
    }
    // Provider-compatible role=user reports must not replace the human subject, including during
    // compaction recall and glue-only continuations.
    let mut history = vec![turn("user", "fix the router deadline")];
    for key in [
        "dial_worker_result",
        "dial_side_result",
        "dial_compaction_summary",
    ] {
        let mut report = turn("user", "Image generation uses session context.");
        report[key] = if key == "dial_compaction_summary" {
            json!(true)
        } else {
            json!("task-1")
        };
        history.push(report);
    }
    runtime.observe_owned(&auth, history.clone()).unwrap();
    let continuation = runtime
        .prepare_prompt(&auth, "continue", &mut runner)
        .unwrap()
        .unwrap();
    assert!(continuation.context.is_none());
    assert!(continuation.commit(&auth));
    assert!(
        runtime
            .compaction_context(&auth, &history, &mut runner)
            .unwrap()
            .is_none()
    );
    let explicit = runtime
        .execute_tool(
            &auth,
            &json!({"action":"recall","query":"image generation"}),
            &mut runner,
        )
        .unwrap();
    assert!(!explicit["items"].as_array().unwrap().is_empty());
    let matching = runtime
        .prepare_prompt(&auth, "image generation", &mut runner)
        .unwrap()
        .unwrap();
    assert!(
        matching.context.unwrap().contains("Image generation"),
        "filtered facts must not become shown"
    );
}

#[test]
fn semantic_setup_failure_reports_keyword_fallback_once_and_off_stays_quiet() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir(&project).unwrap();
    let layout = Layout::with_user_dir(&project, dir.path().join("home")).unwrap();
    let config = MemoryConfig {
        backend: MemoryBackendId::Semantic,
        ..MemoryConfig::default()
    };
    let runtime = MemoryRuntime::with_scope(
        &layout,
        &config,
        authority("a"),
        bank_scope(&layout, &config),
        None,
        Err("embedding endpoint refused connection".into()),
        None,
    )
    .unwrap();
    let notice = runtime.take_reachability_notice().unwrap();
    assert!(
        notice.contains("keyword") && notice.contains("refused connection"),
        "{notice}"
    );
    assert!(runtime.take_reachability_notice().is_none());
    let (disabled, _) = semantic_runtime(dir.path(), None);
    assert!(disabled.take_reachability_notice().is_none());
}
