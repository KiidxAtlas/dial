//! `dial-client` against the real executable: the lifecycle a frontend depends on (negotiation,
//! approvals, coded errors, disconnect accounting and reconnect-by-resume), with the local
//! scripted provider and no real accounts.
use super::*;
use dial_client::{Client, ClientError, Decision, Effect, HandoffPoll, Launch, Message};

const WAIT: Duration = Duration::from_secs(30);

fn launch(env: &Env, server: &Server) -> Launch {
    Launch::new(env!("CARGO_BIN_EXE_dial"))
        .args([
            "--endpoint",
            &server.url,
            "--model",
            "scripted",
            "--sandbox",
            "off",
        ])
        .env("DIAL_HOME", env.home.path())
        .current_dir(env.project.path())
}

fn ask_before_writes(env: &Env) {
    let config = env.home.path().join("config.toml");
    let previous = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("approval = \"ask\"\n{previous}")).unwrap();
}

fn code(error: ClientError) -> String {
    match error {
        ClientError::Rpc { error, .. } => error.code.unwrap_or_default(),
        other => panic!("expected an engine error, got {other}"),
    }
}

/// Next message other than streaming noise, failing the test on timeout.
fn next(client: &mut Client) -> Message {
    client
        .poll(WAIT)
        .unwrap_or_else(|| panic!("no message within {WAIT:?}"))
}

#[test]
fn deferred_rpc_startup_only_persists_intentional_sessions() {
    let env = Env::new();
    let server = Server::new(vec![text("answer")]);
    let launch = launch(&env, &server).env("DIAL_DEFER_SESSION", "1");
    let layout =
        dial::config::paths::Layout::with_user_dir(env.project.path(), env.home.path().into())
            .unwrap();
    let count = || {
        dial::storage::session::Session::list(&layout, usize::MAX)
            .unwrap()
            .len()
    };
    let mut client = Client::connect(&launch, WAIT).unwrap();
    let id = client.ready().session_id.clone();
    client.call("state", json!({}), WAIT).unwrap();
    assert!(
        client
            .call(
                "save_session",
                json!({"session_id":"ffffffffffffffff"}),
                WAIT
            )
            .is_err()
    );
    assert_eq!(count(), 0);
    client.call("send", json!({"text":"first"}), WAIT).unwrap();
    assert!(client.shutdown(WAIT).unwrap().success());
    assert_eq!(count(), 1);
    for _ in 0..3 {
        let mut client = Client::connect(&launch, WAIT).unwrap();
        assert!(client.resume("ffffffffffffffff", WAIT).is_err());
        assert_eq!(client.resume(&id, WAIT).unwrap()["session_id"], id);
        assert!(client.shutdown(WAIT).unwrap().success());
        assert_eq!(count(), 1);
    }
    let mut client = Client::connect(&launch, WAIT).unwrap();
    client.call("new_session", json!({}), WAIT).unwrap();
    assert!(client.shutdown(WAIT).unwrap().success());
    assert_eq!(count(), 2);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    let draft = client.ready().session_id.clone();
    for _ in 0..2 {
        let saved = client
            .call("save_session", json!({"session_id":draft}), WAIT)
            .unwrap();
        assert_eq!(saved["session_id"], draft);
    }
    let renamed = client
        .call(
            "rename_session",
            json!({"session_id":draft,"title":"Draft"}),
            WAIT,
        )
        .unwrap();
    assert_eq!(renamed["title"], "Draft");
    assert!(client.shutdown(WAIT).unwrap().success());
    assert_eq!(count(), 3);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    assert_eq!(client.resume(&draft, WAIT).unwrap()["session_id"], draft);
    assert!(client.shutdown(WAIT).unwrap().success());
    assert_eq!(count(), 3);
}

#[test]
fn provider_admin_lists_and_cancels_without_creating_a_chat() {
    let env = Env::new();
    let layout =
        dial::config::paths::Layout::with_user_dir(env.project.path(), env.home.path().into())
            .unwrap();
    let secret = "fixture-key-not-for-the-wire";
    let proxy = "https://global.example.invalid/v1";
    std::fs::write(
        env.home.path().join("config.toml"),
        format!("[providers.global_fixture]\nbase_url = {proxy:?}\nlabel = 'Global fixture'\n"),
    )
    .unwrap();
    std::fs::create_dir_all(&layout.state_dir).unwrap();
    std::fs::write(layout.state_dir.join("config.toml"),
        "[providers.project_fixture]\nbase_url = 'https://project.example.invalid/v1'\nlabel = 'Project fixture'\n"
    ).unwrap();
    dial::llm::catalog::save_credential(env.home.path(), proxy, secret).unwrap();

    for workspace in [false, true] {
        let launch = Launch::new(env!("CARGO_BIN_EXE_dial"))
            .arg("--provider-admin")
            .env("DIAL_HOME", env.home.path())
            .env("DIAL_SUBSCRIPTION_AUTH_HOME", env.home.path())
            .current_dir(env.project.path());
        let launch = if workspace {
            launch.arg("--dir").arg(env.project.path())
        } else {
            launch
        };
        let mut client = Client::connect(&launch, WAIT).unwrap();
        assert!(client.ready().session_id.is_empty());
        for method in ["state", "send", "new_session", "settings", "apply_settings"] {
            assert!(!client.supports(method), "setup exposed {method}");
        }
        // Without a project, setup also edits the user's own endpoints, and nothing else. A folder
        // that saves its own endpoints is refused rather than shown as the user's settings.
        assert_eq!(client.supports("set_setting"), !workspace);
        if !workspace {
            let added = json!({"base_url":"http://127.0.0.1:9/v1","label":"Added"});
            let save = json!({"key":"providers.added","value":added});
            let error = client.call("set_setting", save.clone(), WAIT).unwrap_err();
            assert!(error.to_string().contains("own saved endpoints"), "{error}");
            let project = layout.state_dir.join("config.toml");
            let kept = std::fs::read_to_string(&project).unwrap();
            std::fs::remove_file(&project).unwrap();
            assert_eq!(
                client.call("set_setting", save, WAIT).unwrap()["scope"],
                "global"
            );
            let table = client
                .call("get_settings", json!({"key":"providers"}), WAIT)
                .unwrap();
            assert_eq!(table["value"]["added"]["label"], "Added");
            for (method, refused) in [
                ("set_setting", json!({"key":"model","value":"other"})),
                ("set_setting", json!({"key":"providers.","value":{}})),
                (
                    "set_setting",
                    json!({"key":"providers.added","value":added,"scope":"project"}),
                ),
                ("get_settings", json!({})),
                ("list_models", json!({})),
            ] {
                let error = client.call(method, refused, WAIT).unwrap_err();
                assert_eq!(code(error), "invalid_params", "{method}");
            }
            let removed = client
                .call("reset_setting", json!({"key":"providers.added"}), WAIT)
                .unwrap();
            assert_eq!(removed["removed"], true);
            std::fs::write(&project, kept).unwrap();
        }
        let list = client.call("auth_providers", json!({}), WAIT).unwrap();
        assert!(!list.to_string().contains(secret));
        let keys = list["endpoint_keys"].as_array().unwrap();
        assert!(
            keys.iter()
                .any(|p| p["provider"] == "api-key:global_fixture" && p["key_saved"] == true)
        );
        assert_eq!(
            keys.iter()
                .any(|p| p["provider"] == "api-key:project_fixture"),
            workspace
        );
        let provider = json!({"provider":"api-key:global_fixture"});
        let request = client.request("login", provider.clone()).unwrap();
        match next(&mut client) {
            Message::Event(e) => {
                assert_eq!(e.kind, "auth_prompt");
                assert_eq!(e.body["provider"], provider["provider"]);
                assert_eq!(e.body["secret"], true);
                assert!(!e.body.to_string().contains(secret));
            }
            other => panic!("expected typed auth prompt, got {other:?}"),
        }
        assert_eq!(
            client.call("auth_cancel", provider, WAIT).unwrap()["cancelling"],
            true
        );
        match next(&mut client) {
            Message::Response {
                id,
                result: Err(error),
                ..
            } => {
                assert_eq!(id, request);
                assert!(error.message.contains("cancelled"));
            }
            other => panic!("expected cancelled login, got {other:?}"),
        }
        assert!(client.shutdown(WAIT).unwrap().success());
        assert!(!layout.sessions_dir().exists());
        assert!(!layout.checkpoints_dir().exists());
    }
    assert!(dial::llm::catalog::stored_credential_urls(env.home.path()).contains(proxy));

    // Parse errors can quote the source line. The auth-only path must not return it to the UI.
    std::fs::write(
        env.home.path().join("config.toml"),
        format!("api_key = '{secret}\n"),
    )
    .unwrap();
    let mut client = Client::connect(
        &Launch::new(env!("CARGO_BIN_EXE_dial"))
            .arg("--provider-admin")
            .env("DIAL_HOME", env.home.path())
            .current_dir(env.project.path()),
        WAIT,
    )
    .unwrap();
    let error = client
        .call("login", json!({"provider":"api-key:global_fixture"}), WAIT)
        .unwrap_err();
    assert!(!error.to_string().contains(secret));
    assert_eq!(code(error), "invalid_params");
    assert!(client.shutdown(WAIT).unwrap().success());
}

/// The setup process starts in the home folder, so what that folder holds must neither appear as
/// the user's own nor be changed.
#[test]
fn provider_admin_sets_up_connectors_skills_and_the_default_model_for_every_project() {
    let env = Env::new();
    let here = env.project.path();
    let layout = dial::config::paths::Layout::with_user_dir(here, env.home.path().into()).unwrap();
    let skill = |dir: std::path::PathBuf, name: &str| {
        std::fs::create_dir_all(&dir).unwrap();
        let text = format!("---\nname: {name}\ndescription: Fixture skill\n---\nDo it.\n");
        std::fs::write(dir.join("SKILL.md"), text).unwrap();
    };
    skill(here.join(".dial/skills/trap-dial"), "trap-dial");
    skill(here.join(".cursor/skills/trap-cursor"), "trap-cursor");
    let source = tempfile::tempdir().unwrap();
    skill(source.path().join("wanted"), "wanted");
    let server = "program = 'never-run'\n";
    std::fs::write(
        env.home.path().join("config.toml"),
        format!("[mcp.mine]\n{server}"),
    )
    .unwrap();
    std::fs::create_dir_all(&layout.state_dir).unwrap();
    let project_config = layout.state_dir.join("config.toml");
    let trap = format!("model = 'ollama/trap'\n[mcp.trap]\n{server}");
    std::fs::write(&project_config, &trap).unwrap();

    let launch = Launch::new(env!("CARGO_BIN_EXE_dial"))
        .arg("--provider-admin")
        .env("DIAL_HOME", env.home.path())
        .env("DIAL_SUBSCRIPTION_AUTH_HOME", env.home.path())
        .current_dir(here);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    // Changes may send progress events before their reply.
    let mut call = |method: &str, params: Value| client.call(method, params, WAIT);

    let listed = call("list_extensions", json!({})).unwrap();
    assert!(!listed.to_string().contains("trap"), "{listed}");
    let rows = listed["mcp"].as_array().unwrap().clone();
    let row = |id: &str| rows.iter().find(|row| row["id"] == id).unwrap();
    assert_eq!(row("mine")["origin"], "installed");
    assert_eq!(row("filesystem")["needs_project"], true);
    assert_eq!(row("git")["needs_project"], true);
    assert_eq!(row("github").get("needs_project"), None);

    for (method, params) in [
        // These save one folder's path, and there is no project folder to save.
        (
            "extension_action",
            json!({"intent":{"op":"install_curated_mcp","id":"filesystem"},"confirm":true}),
        ),
        (
            "extension_action",
            json!({"intent":{"op":"install_mcp","id":" git "},"confirm":true}),
        ),
        (
            "extension_action",
            json!({"intent":{"op":"toggle_mcp","id":"mine","enable":true},"scope":"project"}),
        ),
        (
            "extension_action",
            json!({"intent":{"op":"remove_mcp","id":"mine"}}),
        ),
        (
            "skill_action",
            json!({"action":"import","path":source.path(),"scope":"project","confirm":true}),
        ),
        (
            "set_setting",
            json!({"key":"model","value":"ollama/x","scope":"project"}),
        ),
        ("set_setting", json!({"key":"mcp","value":{}})),
        (
            "set_setting",
            json!({"key":"mcp.mine.program","value":"other"}),
        ),
        ("get_settings", json!({"key":"mcp.mine"})),
        ("set_settings", json!({"values":{"model":"x"}})),
        (
            "set_settings",
            json!({"values":{"model":"x","provider":"y","permissions":{}}}),
        ),
        (
            "set_settings",
            json!({"values":{"model":"x","provider":"y"},"scope":"project"}),
        ),
    ] {
        let error = call(method, params.clone()).unwrap_err();
        assert_eq!(code(error), "invalid_params", "{method} {params}");
    }

    let added = json!({"key":"mcp.added","value":{"url":"https://mcp.example.invalid"}});
    assert_eq!(call("set_setting", added).unwrap()["scope"], "global");
    for (intent, saved) in [
        (json!({"op":"toggle_mcp","id":"mine","enable":false}), true),
        (json!({"op":"remove_mcp","id":"added"}), true),
    ] {
        let reply = call("extension_action", json!({"intent":intent,"confirm":true})).unwrap();
        assert_eq!(reply["ok"], saved, "{reply}");
        assert_eq!(reply["saved_scope"], "global");
    }
    let listed = call("list_extensions", json!({})).unwrap();
    let rows = listed["mcp"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["id"] == "mine" && r["state"] == "disabled")
    );
    assert!(!rows.iter().any(|r| r["id"] == "added"));

    call(
        "skill_action",
        json!({"action":"import","path":source.path(),"confirm":true}),
    )
    .unwrap();
    let off = call(
        "skill_action",
        json!({"action":"disable","name":"wanted","confirm":true}),
    )
    .unwrap();
    assert!(
        off["text"].as_str().unwrap().contains("wanted [off;"),
        "{off}"
    );
    let skills = call("list_skills", json!({})).unwrap();
    assert!(!skills.to_string().contains("trap"), "{skills}");
    assert!(env.home.path().join("skills/wanted/SKILL.md").exists());

    let chosen = json!({"values":{"provider":"ollama","model":"chosen"},"scope":"global"});
    call("set_settings", chosen).unwrap();
    for (key, value) in [("provider", "ollama"), ("model", "chosen")] {
        let saved = call("get_settings", json!({"key":key})).unwrap();
        assert_eq!(saved["value"], value);
        assert_eq!(saved["scope"], "global");
    }

    assert!(client.shutdown(WAIT).unwrap().success());
    assert_eq!(std::fs::read_to_string(&project_config).unwrap(), trap);
    let kept = std::fs::read_dir(here.join(".dial/skills"))
        .unwrap()
        .count();
    assert_eq!(kept, 1);
    let projects = std::fs::read_dir(env.home.path().join("projects")).unwrap();
    assert_eq!(projects.count(), 1, "the temporary folder left saved state");
    assert!(!layout.sessions_dir().exists());

    let client = Client::connect(&launch.arg("--dir").arg(here), WAIT).unwrap();
    assert!(!client.supports("list_extensions") && !client.supports("skill_action"));
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn interactive_draft_review_requires_opt_in_and_correlated_presented_consent() {
    const DRAFT: &str = "## Objective\nAnswer concisely and distinguish evidence from guesses.";
    const PROMPT: &str = "Please explain the existing architecture and keep the current behavior for callers, follow the conventions already used in this project, and explain anything surprising you find along the way so I can understand the result before we discuss any changes.";
    // A legacy interactive client must not auto-accept or get stuck waiting for a new prompt kind.
    for consent in [None, Some(false), Some(true)] {
        let env = Env::new();
        let config = env.home.path().join("config.toml");
        let mut content = std::fs::read_to_string(&config).unwrap();
        content.push_str("[experimental]\nturn_optimizer=true\n[ask]\nenabled=false\n");
        std::fs::write(config, content).unwrap();
        let server = Server::new(vec![text(DRAFT), text("Reviewed answer.")]);
        let launch = launch(&env, &server)
            .interactive(true)
            .draft_review(consent.is_some());
        let mut client = Client::connect(&launch, WAIT).unwrap();
        assert_eq!(client.draft_review(), consent.is_some());
        let turn = client.request("send", json!({"text": PROMPT})).unwrap();
        let mut question_id = None;
        let mut closed = false;
        let result = loop {
            match next(&mut client) {
                Message::Event(event) if event.kind == "question" => {
                    let accept = consent.expect("draft review was not negotiated");
                    assert!(question_id.is_none());
                    assert_eq!(event.request_id(), Some(turn));
                    let request = &event.body["request"];
                    assert_eq!(request["purpose"], "draft_review");
                    assert_eq!(request["questions"][0]["question"], DRAFT);
                    assert_eq!(request["session_id"], client.ready().session_id);
                    assert_eq!(
                        server.requests.lock().len(),
                        1,
                        "main model ran before consent"
                    );
                    question_id = request["question_id"].as_str().map(str::to_owned);
                    let correlation = json!({
                        "question_id": request["question_id"],
                        "session_id": request["session_id"],
                        "generation": request["generation"],
                    });
                    let mut answer = correlation.clone();
                    answer["kind"] = json!(if accept { "answers" } else { "cancel" });
                    if accept {
                        answer["results"] = json!([{
                            "id":request["questions"][0]["id"],
                            "selectedOptions":[request["questions"][0]["options"][0]["label"]],
                        }]);
                    }
                    assert_eq!(
                        code(
                            client
                                .call("question_answer", answer.clone(), WAIT)
                                .unwrap_err()
                        ),
                        "not_pending"
                    );
                    let mut stale = correlation.clone();
                    stale["generation"] = json!(0);
                    assert_eq!(
                        code(client.call("question_presented", stale, WAIT).unwrap_err()),
                        "not_pending"
                    );
                    client
                        .call("question_presented", correlation.clone(), WAIT)
                        .unwrap();
                    let mut invalid = correlation;
                    invalid["kind"] = json!("chat");
                    assert_eq!(
                        code(client.call("question_answer", invalid, WAIT).unwrap_err()),
                        "invalid_params"
                    );
                    assert_eq!(server.requests.lock().len(), 1);
                    client
                        .call("question_answer", answer.clone(), WAIT)
                        .unwrap();
                    assert_eq!(
                        code(client.call("question_answer", answer, WAIT).unwrap_err()),
                        "not_pending"
                    );
                }
                Message::Event(event) if event.kind == "question_closed" => {
                    assert_eq!(event.body["question_id"].as_str(), question_id.as_deref());
                    assert_eq!(
                        event.body["outcome"],
                        if consent == Some(true) {
                            "answered"
                        } else {
                            "cancelled"
                        }
                    );
                    closed = true;
                }
                Message::Response { id, result, .. } if id == turn => break result,
                Message::Disconnected { .. } => panic!("disconnected during draft review"),
                _ => {}
            }
        };
        assert_eq!(closed, consent.is_some());
        if consent == Some(true) {
            assert_eq!(result.unwrap()["text"], "Reviewed answer.");
            let requests = server.requests.lock();
            assert_eq!(requests.len(), 2);
            assert!(
                requests[1]["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|msg| {
                        let content = msg["content"].as_str().unwrap_or_default();
                        msg["role"] == "user" && content.contains(PROMPT) && content.contains(DRAFT)
                    })
            );
        } else {
            assert!(
                result.is_err(),
                "unaccepted draft must not succeed: {result:?}"
            );
            assert_eq!(server.requests.lock().len(), 1);
        }
        assert!(client.shutdown(WAIT).unwrap().success());
    }
}

#[test]
fn collab_turn_recovers_project_decisions_after_restarting() {
    const DECISION: &str = "We chose a small offline pilot called Lantern.";
    let env = Env::new();
    let server = Server::new(vec![text("Let's plan the pilot."), text("Lantern.")]);
    let launch = launch(&env, &server);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    let session = client.ready().session_id.clone();
    client
        .call(
            "send",
            json!({"text": DECISION, "client_context": {"collab_mode": true}}),
            WAIT,
        )
        .unwrap();
    assert!(client.shutdown(WAIT).unwrap().success());

    let mut client = Client::connect(&launch, WAIT).unwrap();
    client.resume(&session, WAIT).unwrap();
    assert_eq!(client.state(WAIT).unwrap()["session_id"], session);
    let reply = client
        .call(
            "send",
            json!({"text": "What did we decide to do first?", "client_context": {"collab_mode": true}}),
            WAIT,
        )
        .unwrap();
    assert_eq!(reply["text"], "Lantern.");
    let requests = server.requests.lock();
    let messages = requests[1]["messages"].as_array().unwrap();
    assert!(messages.iter().any(|message| {
        message["role"] == "user" && message["content"].to_string().contains(DECISION)
    }));
    assert!(messages.iter().any(|message| {
        message["content"]
            .to_string()
            .contains("Collab partner: you are the user's cofounder")
    }));
    drop(requests);
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn collab_turn_saves_project_memory_for_another_session() {
    const FACT: &str = "Lantern pilot targets small libraries.";
    let env = Env::new();
    let config = env.home.path().join("config.toml");
    let previous = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{previous}\n[memory]\nbackend = \"provenance\"\n"),
    )
    .unwrap();
    let server = Server::new(vec![
        call(
            "memory",
            json!({"action":"save","scope":"project","content":FACT,"source":"user"}),
        ),
        text("Noted the pilot audience."),
        call(
            "memory",
            json!({"action":"recall","scope":"project","query":"Lantern"}),
        ),
        text("Small libraries."),
    ]);
    let launch = launch(&env, &server);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    let first = client.ready().session_id.clone();
    let request = client
        .request(
            "send",
            json!({
                "text": format!("Remember this for the project: {FACT}"),
                "client_context": {"collab_mode": true}
            }),
        )
        .unwrap();
    loop {
        match next(&mut client) {
            Message::Event(event) => {
                if let Some(approval) = event.approval() {
                    assert_eq!(approval.tool, "memory");
                    client
                        .approve(&approval.approval_id, Decision::Allow, WAIT)
                        .unwrap();
                }
            }
            Message::Response { id, result, .. } if id == request => {
                result.unwrap();
                break;
            }
            _ => {}
        }
    }
    assert!(client.shutdown(WAIT).unwrap().success());
    let mut client = Client::connect(&launch, WAIT).unwrap();
    assert_ne!(client.ready().session_id, first);
    client
        .call(
            "send",
            json!({"text":"Who is the Lantern pilot for?"}),
            WAIT,
        )
        .unwrap();
    let requests = server.requests.lock();
    assert!(
        requests[3]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "tool" && message["content"].to_string().contains(FACT)
            })
    );
    drop(requests);
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn collab_turn_does_not_offer_memory_when_disabled() {
    let env = Env::new();
    let config = env.home.path().join("config.toml");
    let previous = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{previous}\n[memory]\nbackend = 'off'\n")).unwrap();
    let server = Server::new(vec![text("Project memory is off.")]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    client
        .call(
            "send",
            json!({"text":"Remember our pilot audience", "client_context":{"collab_mode":true}}),
            WAIT,
        )
        .unwrap();
    let requests = server.requests.lock();
    let tools = requests[0]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    assert!(
        !tools
            .iter()
            .any(|tool| tool["function"]["name"] == "memory")
    );
    drop(requests);
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn collab_turn_can_raise_a_lead_and_get_an_answer_without_leaking_mode() {
    let env = Env::new();
    let server = Server::new(vec![
        call("tools", json!({"action":"load","names":["ask"]})),
        call(
            "ask",
            json!({"questions": [{
                "id": "lead", "header": "Promising lead",
                "question": "The failing test points to startup. Should we trace startup or retry?",
                "options": [{"label": "Trace startup"}, {"label": "Trace retry"}]
            }]}),
        ),
        text("We'll trace startup."),
        text("Ordinary turn."),
    ]);
    let mut client = Client::connect(&launch(&env, &server).interactive(true), WAIT).unwrap();
    let turn = client
        .request(
            "send",
            json!({
                "text": "Help me investigate the failing test",
                "client_context": {"collab_mode": true}
            }),
        )
        .unwrap();
    let question = loop {
        match next(&mut client) {
            Message::Event(event) if event.kind == "question" => {
                assert_eq!(event.request_id(), Some(turn));
                let requests = server.requests.lock();
                assert!(
                    requests.last().unwrap()["tools"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|tool| { tool["function"]["name"] == "ask" }),
                    "ask must be callable before the model requests human input"
                );
                break event.body["request"].clone();
            }
            Message::Response { id, result, .. } if id == turn => {
                let requests = server.requests.lock();
                let offered: Vec<_> = requests[0]["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|tool| tool["function"]["name"].as_str())
                    .collect();
                let tool_results: Vec<_> = requests
                    .iter()
                    .filter_map(|request| request["messages"].as_array())
                    .flatten()
                    .filter(|message| message["role"] == "tool")
                    .map(|message| &message["content"])
                    .collect();
                panic!(
                    "turn completed without a question; outcome: {:?}; offered: {offered:?}; tool results: {tool_results:?}",
                    result.as_ref().map(|result| &result["outcome"])
                );
            }
            _ => {}
        }
    };
    assert_eq!(question["questions"][0]["header"], "Promising lead");
    let mut correlation = json!({
        "question_id": question["question_id"],
        "generation": question["generation"],
        "session_id": question["session_id"],
    });
    client
        .call("question_presented", correlation.clone(), WAIT)
        .unwrap();
    correlation["kind"] = json!("answers");
    correlation["results"] = json!([{"id":"lead", "selectedOptions":["Trace startup"]}]);
    client.call("question_answer", correlation, WAIT).unwrap();
    let reply = loop {
        if let Message::Response { id, result, .. } = next(&mut client)
            && id == turn
        {
            break result.unwrap();
        }
    };
    assert_eq!(reply["text"], "We'll trace startup.");

    client
        .call("send", json!({"text":"Ordinary turn"}), WAIT)
        .unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 4);
    assert!(
        !requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["function"]["name"] == "ask")
    );
    assert!(
        requests[0]["messages"]
            .to_string()
            .contains("Collab partner")
    );
    assert!(
        requests[2]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "tool"
                    && message["content"].to_string().contains("Trace startup")
            })
    );
    assert!(
        !requests[3]["messages"]
            .to_string()
            .contains("Collab partner")
    );
    drop(requests);
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn collab_turn_can_compare_sources_and_return_a_draft_in_one_handoff() {
    let env = Env::new();
    let context = "The Lantern pilot is for small libraries.";
    let bulletin = "The library association bulletin accepts pilot announcements.";
    let forum = "The librarians' forum does not allow promotional posts.";
    for (name, contents) in [
        ("README.md", context),
        ("association-rules.md", bulletin),
        ("forum-rules.md", forum),
    ] {
        std::fs::write(env.project.path().join(name), contents).unwrap();
    }
    let recommendation = "Start with the association bulletin (association-rules.md), not the forum (forum-rules.md). I don't know its current reach. Draft: Small libraries, would you like to try Lantern?";
    let server = Server::new(vec![
        call("read", json!({"path":"README.md"})),
        call("read", json!({"path":"association-rules.md"})),
        call("read", json!({"path":"forum-rules.md"})),
        text(recommendation),
    ]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let reply = client
        .call(
            "send",
            json!({"text":"Ugh, I don't know where to start with marketing. We saved both channels' rules in the project.", "client_context":{"collab_mode":true}}),
            WAIT,
        )
        .unwrap();
    assert_eq!(reply["text"], recommendation);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 4);
    let messages = requests[3]["messages"].as_array().unwrap();
    for finding in [context, bulletin, forum] {
        assert!(messages.iter().any(|message| {
            message["role"] == "tool" && message["content"].to_string().contains(finding)
        }));
    }
    drop(requests);
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn installed_ollama_embedding_lists_and_assigns_without_a_refresh_or_server() {
    let env = Env::new();
    let store = tempfile::tempdir().unwrap();
    let manifests = store
        .path()
        .join("manifests/registry.ollama.ai/library/custom-vectors");
    let blobs = store.path().join("blobs");
    std::fs::create_dir_all(&manifests).unwrap();
    std::fs::create_dir_all(&blobs).unwrap();
    let put = |n, media, bytes: &[u8]| {
        let sha = format!("{n:064x}");
        std::fs::write(blobs.join(format!("sha256-{sha}")), bytes).unwrap();
        json!({"digest":format!("sha256:{sha}"),"mediaType":media,"size":bytes.len()})
    };
    let config = put(
        1,
        "application/vnd.docker.container.image.v1+json",
        br#"{"model_format":"gguf","capabilities":["embedding"]}"#,
    );
    // A metadata-only GGUF fixture, explicitly declared as embedding by Ollama's config.
    use dial_llm::llm::local_format::gguf_fixtures::{header, string};
    let model = put(
        2,
        "application/vnd.ollama.image.model",
        &header(&[("general.architecture", string("bert"))]),
    );
    std::fs::write(
        manifests.join("latest"),
        json!({"schemaVersion":2,"config":config,"layers":[model]}).to_string(),
    )
    .unwrap();

    let server = Server::new(vec![]);
    let endpoint = server.url.trim_end_matches("/v1");
    let launch = launch(&env, &server)
        .env("HOME", env.home.path())
        .env("OLLAMA_MODELS", store.path())
        .env("OLLAMA_BASE_URL", endpoint);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    let rows = client
        .call(
            "list_models",
            json!({"purpose":"embedding","provider":"ollama"}),
            WAIT,
        )
        .unwrap();
    let rows = rows["models"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["model_id"], "custom-vectors:latest");
    assert_eq!(rows[0]["base_url"], endpoint);
    assert_eq!(rows[0]["current"], false);

    let saved = client
        .call(
            "set_role_model",
            json!({"role":"embedding","provider":"ollama","model_id":"custom-vectors:latest"}),
            WAIT,
        )
        .unwrap();
    assert_eq!(saved["saved"], true);
    let settings = std::fs::read_to_string(env.home.path().join("config.toml"))
        .unwrap()
        .parse::<toml::Table>()
        .unwrap();
    let role = &settings["model_roles"]["embedding"];
    assert_eq!(role["provider"].as_str(), Some("ollama"));
    assert_eq!(role["model"].as_str(), Some("custom-vectors:latest"));
    assert_eq!(role["base_url"].as_str(), Some(endpoint));
    assert_eq!(role["protocol"].as_str(), Some("ollama"));
    assert!(server.requests.lock().is_empty());
}

#[test]
fn typed_lsp_status_round_trips_without_inference_or_effectful_actions() {
    use dial_client::LspQuery;

    let env = Env::new();
    let config = env.home.path().join("config.toml");
    let settings = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        settings.replace("integrations = []", "integrations = [\"lsp\"]"),
    )
    .unwrap();
    let server = Server::new(vec![]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let reply = client
        .lsp(
            LspQuery {
                path: Some("main.rs"),
                ..LspQuery::default()
            },
            WAIT,
        )
        .unwrap();
    let status: Value = serde_json::from_str(&reply.text).unwrap();
    assert_eq!(status["starts_servers"], false);
    assert_eq!(
        code(
            client
                .call("lsp", json!({"action":"reload"}), WAIT)
                .unwrap_err()
        ),
        "invalid_params"
    );
    assert!(server.requests.lock().is_empty());
}

#[test]
fn private_ask_requires_consent_and_leaves_messages_unchanged() {
    let env = Env::new();
    let server = Server::new(vec![text("private reply")]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let before = client.call("messages", json!({}), WAIT).unwrap();
    assert_eq!(
        code(
            client
                .call("private_ask", json!({"text":"private question"}), WAIT)
                .unwrap_err()
        ),
        "refused"
    );
    assert!(server.requests.lock().is_empty());
    let result = client
        .call(
            "private_ask",
            json!({"text":"private question","confirm":true}),
            WAIT,
        )
        .unwrap();
    assert_eq!(result["answer"], "private reply");
    assert_eq!(client.call("messages", json!({}), WAIT).unwrap(), before);
}

/// A missing key must not stop the engine: the client needs it running to add the key or switch.
#[test]
fn missing_provider_key_starts_the_engine_and_recovers_without_a_restart() {
    for switch in [false, true] {
        let env = Env::new();
        let server = Server::new(vec![text("recovered")]);
        let config = env.home.path().join("config.toml");
        let previous = std::fs::read_to_string(&config).unwrap();
        std::fs::write(
            &config,
            format!(
                "provider = 'keyed'\nmodel = 'scripted'\n{previous}\n\
                 [providers.keyed]\nbase_url = '{url}'\napi_key_env = 'DIAL_TEST_ABSENT_PROVIDER_KEY'\n\
                 [providers.open]\nbase_url = '{url}'\n\
                 [model_roles.small]\nprovider = 'open'\nmodel = 'scripted'\n",
                url = server.url
            ),
        )
        .unwrap();
        let launch = Launch::new(env!("CARGO_BIN_EXE_dial"))
            .args(["--sandbox", "off"])
            .env("DIAL_HOME", env.home.path())
            .current_dir(env.project.path());
        let mut client = Client::connect(&launch, WAIT).unwrap();
        loop {
            if let Message::Event(event) = next(&mut client)
                && event.kind == "notice"
                && event.body["message"]
                    .as_str()
                    .is_some_and(|text| text.contains("credentials are missing"))
            {
                break;
            }
        }
        let error = client
            .call("send", json!({"text":"too early"}), WAIT)
            .unwrap_err();
        assert!(
            error.to_string().contains("credentials are missing"),
            "{error}"
        );
        assert_eq!(code(error), "refused");
        assert!(server.requests.lock().is_empty());
        if switch {
            client
                .call(
                    "set_model",
                    json!({"provider":"open","model_id":"scripted"}),
                    WAIT,
                )
                .unwrap();
        } else {
            dial::llm::catalog::save_credential(env.home.path(), &server.url, "fixture-key")
                .unwrap();
        }
        client.call("send", json!({"text":"hello"}), WAIT).unwrap();
        assert!(!server.requests.lock().is_empty());
        assert!(client.shutdown(WAIT).unwrap().success());
    }
}

#[test]
fn first_run_client_can_connect_and_list_sign_in_providers_without_a_model() {
    let env = Env::new();
    let launch = Launch::new(env!("CARGO_BIN_EXE_dial"))
        .env("DIAL_HOME", env.home.path())
        .env("DIAL_SUBSCRIPTION_AUTH_HOME", env.home.path())
        .current_dir(env.project.path());
    let mut client = Client::connect(&launch, WAIT).unwrap();
    assert!(client.ready().model.is_empty());
    let list = client.call("auth_providers", json!({}), WAIT).unwrap();
    let providers = list["providers"].as_array().unwrap();
    for provider in ["anthropic", "openai"] {
        assert!(providers.iter().any(|p| p["provider"] == provider));
    }
    let key_provider = "api-key:abliteration";
    assert!(
        list["key_providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["provider"] == key_provider
                && p["key_saved"] == false
                && p["can_remove"] == true)
    );
    let login = client
        .request("login", json!({"provider":key_provider}))
        .unwrap();
    let prompt = loop {
        if let Message::Event(e) = next(&mut client)
            && e.kind == "auth_prompt"
        {
            assert_eq!(e.body["secret"], true);
            break e.body["prompt_id"].clone();
        }
    };
    let removal = json!({"provider":key_provider,"confirm":true});
    assert_eq!(
        code(
            client
                .call("remove_api_key", removal.clone(), WAIT)
                .unwrap_err()
        ),
        "busy"
    );
    client
        .call(
            "auth_code",
            json!({"prompt_id":prompt,"code":"fixture-key"}),
            WAIT,
        )
        .unwrap();
    loop {
        if let Message::Response { id, result, .. } = next(&mut client)
            && id == login
        {
            assert!(!result.unwrap().to_string().contains("fixture-key"));
            break;
        }
    }
    for refused in [
        json!({"provider":key_provider}),
        json!({"provider":key_provider,"confirm":false}),
        json!({"provider":"openai","confirm":true}),
        json!({"provider":"api-key:https://example.invalid","confirm":true}),
    ] {
        assert_eq!(
            code(client.call("remove_api_key", refused, WAIT).unwrap_err()),
            "invalid_params"
        );
    }
    let list = client.call("auth_providers", json!({}), WAIT).unwrap();
    assert!(
        list["key_providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["provider"] == key_provider && p["key_saved"] == true)
    );
    assert!(
        client
            .call(
                "login",
                json!({"provider":"api-key:https://example.invalid"}),
                WAIT
            )
            .is_err()
    );
    // The store uses exact URLs. A custom endpoint with a trailing slash is a distinct key.
    let canonical = &dial::llm::catalog::builtin_provider("abliteration")
        .unwrap()
        .base_url;
    let other = format!("{canonical}/");
    dial::llm::catalog::save_credential(env.home.path(), &other, "another-fixture").unwrap();
    assert_eq!(
        client.call("remove_api_key", removal, WAIT).unwrap(),
        json!({"provider":key_provider})
    );
    let list = client.call("auth_providers", json!({}), WAIT).unwrap();
    assert!(
        list["key_providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["provider"] == key_provider && p["key_saved"] == false)
    );
    assert!(dial::llm::catalog::stored_credential_urls(env.home.path()).contains(&other));
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn client_negotiates_and_drives_an_approved_turn_with_coded_refusals() {
    let env = Env::new();
    ask_before_writes(&env);
    let server = Server::new(vec![
        call("write", json!({"path":"result.txt","content":"saved"})),
        text("written"),
    ]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    assert_eq!(client.protocol_version(), 2);
    assert!(client.supports("approve") && client.supports("steer"));
    assert!(!client.ready().session_id.is_empty());
    assert_eq!(client.ready().raw["approval"], "ask");

    // Refusals carry stable codes a frontend can branch on.
    assert_eq!(
        code(
            client
                .approve("approval-0", Decision::Allow, WAIT)
                .unwrap_err()
        ),
        "not_pending"
    );
    assert_eq!(
        code(client.call("steer", json!({"text":"x"}), WAIT).unwrap_err()),
        "not_pending"
    );
    assert_eq!(
        code(
            client
                .call("messages_page", json!({"offset":"zero"}), WAIT)
                .unwrap_err()
        ),
        "invalid_params"
    );
    assert!(matches!(
        client.call("no_such_method", json!({}), WAIT),
        Err(ClientError::Unsupported(method)) if method == "no_such_method"
    ));
    let turn = client
        .request("send", json!({"text":"write the result"}))
        .unwrap();
    let approval = loop {
        if let Message::Event(event) = next(&mut client)
            && let Some(approval) = event.approval()
        {
            let preview = &event.body["approval_preview"];
            assert!(
                preview["session"]
                    .as_str()
                    .is_some_and(|scope| scope.contains("not saved"))
            );
            assert!(
                preview["project"]
                    .as_str()
                    .is_some_and(|scope| scope.contains("until revoked"))
            );
            assert_eq!(preview["unavailableReason"], Value::Null);
            assert!(
                preview["undo"]
                    .as_str()
                    .is_some_and(|undo| undo.starts_with("Checkpointed:"))
            );
            break approval;
        }
    };
    assert_eq!(approval.tool, "write");
    assert!(!env.project.path().join("result.txt").exists());
    assert_eq!(
        code(
            client
                .call("send", json!({"text":"again"}), WAIT)
                .unwrap_err()
        ),
        "busy"
    );
    assert_eq!(
        code(
            client
                .call(
                    "approve",
                    json!({"approval_id":approval.approval_id,"decision":"maybe"}),
                    WAIT
                )
                .unwrap_err()
        ),
        "invalid_params"
    );
    client
        .approve(&approval.approval_id, Decision::Project, WAIT)
        .unwrap();
    let reply = loop {
        if let Message::Response { id, result, .. } = next(&mut client)
            && id == turn
        {
            break result.unwrap();
        }
    };
    assert_eq!(reply["text"], "written");
    assert_eq!(
        std::fs::read_to_string(env.project.path().join("result.txt")).unwrap(),
        "saved"
    );
    assert_eq!(
        code(
            client
                .approve(&approval.approval_id, Decision::Allow, WAIT)
                .unwrap_err()
        ),
        "not_pending",
        "approval decisions are one-shot"
    );
    assert!(client.outstanding().is_empty());
    assert!(client.shutdown(WAIT).unwrap().success());

    // A fresh engine in the same project should use the saved rule without asking again.
    let server = Server::new(vec![
        call(
            "write",
            json!({"path":"after-restart.txt","content":"allowed"}),
        ),
        text("written after restart"),
    ]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let turn = client
        .request("send", json!({"text":"write another file"}))
        .unwrap();
    loop {
        match next(&mut client) {
            Message::Event(event) => {
                assert_ne!(event.kind, "approval", "project rule was not reused")
            }
            Message::Response { id, result, .. } if id == turn => {
                assert_eq!(result.unwrap()["text"], "written after restart");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(
        std::fs::read_to_string(env.project.path().join("after-restart.txt")).unwrap(),
        "allowed"
    );
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn a_lost_engine_reports_unknown_outcomes_and_a_new_connection_resumes_the_session() {
    let env = Env::new();
    let server = Server::new(vec![
        text("first answer"),
        json!({"wait_for_interrupt":true}),
        text("answer after recovery"),
    ]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let session = client.ready().session_id.clone();
    assert_eq!(
        client
            .call("send", json!({"text":"first prompt"}), WAIT)
            .unwrap()["text"],
        "first answer"
    );

    let turn = client.request("send", json!({"text":"wait"})).unwrap();
    server.wait_for_request(WAIT).expect("first inference");
    server.wait_for_request(WAIT).expect("silent inference");
    client.kill().unwrap();
    let outstanding = loop {
        if let Message::Disconnected { outstanding } = next(&mut client) {
            break outstanding;
        }
    };
    assert_eq!(outstanding.len(), 1, "{outstanding:?}");
    assert_eq!(outstanding[0].id, turn);
    assert_eq!(outstanding[0].effect, Effect::MayHaveApplied);
    assert!(client.is_closed());
    assert!(client.poll(Duration::from_millis(10)).is_none());
    assert!(matches!(
        client.request("state", json!({})),
        Err(ClientError::Disconnected { .. })
    ));
    drop(client);
    server.stopped.send(()).unwrap();

    // Reconnect: a fresh process, negotiated again, resumes the persisted session.
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    client
        .call("resume", json!({"session_id": session}), WAIT)
        .unwrap();
    let history = client
        .call("messages_page", json!({"offset":0,"limit":50}), WAIT)
        .unwrap();
    assert!(
        history["messages"].to_string().contains("first answer"),
        "{history}"
    );
    assert_eq!(
        server.requests.lock().len(),
        2,
        "resume must not replay the lost send"
    );
    assert_eq!(
        client
            .call("send", json!({"text":"explicit recovery prompt"}), WAIT)
            .unwrap()["text"],
        "answer after recovery"
    );
    {
        let requests = server.requests.lock();
        assert_eq!(
            requests.len(),
            3,
            "only the explicit recovery prompt starts inference"
        );
        let user = requests[2]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            user["content"]
                .to_string()
                .contains("explicit recovery prompt"),
            "{user}"
        );
    }
    assert!(client.shutdown(WAIT).unwrap().success());
}

/// A real engine and filesystem with a deterministic local model. A successful write is not
/// evidence of a passing check: first check the wrong value, then verify the exact saved bytes.
#[test]
fn client_write_and_verify_smoke() {
    let env = Env::new();
    std::fs::write(env.project.path().join("input.txt"), "input").unwrap();
    let check = |expected: &str| {
        call(
            "verify",
            json!({"acceptance": {
                "name":format!("check {expected}"),
                "command":format!("grep -Fxq {expected} sample.txt")
            }}),
        )
    };
    let server = Server::new(vec![
        call("search", json!({"action":"paths","pattern":"*.txt"})),
        call("write", json!({"path":"sample.txt", "content":"ready\n"})),
        check("wrong"),
        check("ready"),
        text("Checks finished."),
    ]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let turn = client
        .send("Write sample.txt and check its contents")
        .unwrap();
    let mut results = Vec::new();
    loop {
        match next(&mut client) {
            Message::Event(event) => {
                if let Some(outcome) = event.tool_outcome() {
                    assert_eq!(event.request_id(), Some(turn));
                    let name = event.body["name"].as_str().unwrap();
                    results.push((name.to_owned(), outcome.succeeded()));
                } else if let Some(approval) = event.approval() {
                    assert!(matches!(approval.tool.as_str(), "write" | "verify"));
                    client
                        .approve(&approval.approval_id, Decision::Allow, WAIT)
                        .unwrap();
                }
            }
            Message::Response { id, result, .. } if id == turn => {
                result.unwrap();
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    let requests = server.requests.lock();
    let offered = requests[0]["tools"].as_array().expect("offered functions");
    assert!(offered.iter().any(|t| t["function"]["name"] == "search"));
    assert!(!offered.iter().any(|t| t["function"]["name"] == "glob"));
    drop(requests);
    assert_eq!(
        results,
        [
            ("glob".into(), Some(true)),
            ("write".into(), Some(true)),
            ("bash".into(), Some(false)),
            ("verify".into(), Some(false)),
            ("bash".into(), Some(true)),
            ("verify".into(), Some(true))
        ]
    );
    assert_eq!(
        std::fs::read(env.project.path().join("sample.txt")).unwrap(),
        b"ready\n"
    );
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn client_repairs_failed_check_before_plan_finish() {
    check_client_repair(true);
}

#[test]
fn client_rejects_plan_finish_without_repair() {
    check_client_repair(false);
}

fn check_client_repair(repair: bool) {
    let env = Env::new();
    let config = env.home.path().join("config.toml");
    let previous = std::fs::read_to_string(&config).unwrap();
    std::fs::write(config, format!("{previous}\n[[verification.commands]]\nname='artifact'\ncommand='grep -Fxq ready sample.txt'\nfile_extensions=['txt']\n")).unwrap();
    let check = || call("verify", json!({"targets":["artifact"]}));
    let finish = || {
        call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Artifact verified."}),
        )
    };
    let mut replies = vec![
        call("write", json!({"path":"sample.txt","content":"pending\n"})),
        check(),
    ];
    if repair {
        replies.push(call(
            "edit",
            json!({"action":"modify","path":"sample.txt","old_string":"pending","new_string":"ready"}),
        ));
        replies.push(check());
    }
    replies.push(finish());
    let server = Server::new(replies);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let turn = client
        .send("Make sample.txt contain ready and pass the artifact check.")
        .unwrap();
    let mut results = Vec::new();
    loop {
        match next(&mut client) {
            Message::Event(e) => {
                if let Some(outcome) = e.tool_outcome() {
                    assert_eq!(e.request_id(), Some(turn));
                    let name = e.body["name"].as_str().unwrap();
                    if matches!(name, "write" | "edit" | "verify" | "finish") {
                        results.push((name.to_owned(), outcome.succeeded()));
                    }
                } else if let Some(a) = e.approval() {
                    assert!(matches!(
                        a.tool.as_str(),
                        "write" | "edit" | "verify" | "finish"
                    ));
                    client
                        .approve(&a.approval_id, Decision::Allow, WAIT)
                        .unwrap();
                }
            }
            Message::Response { id, result, .. } if id == turn => {
                let reply = result.unwrap();
                assert_eq!(
                    reply["outcome"],
                    if repair { "completed" } else { "incomplete" },
                    "{:?}",
                    results
                );
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    let mut expected = vec![("write", true), ("verify", false)];
    if repair {
        expected.extend([("edit", true), ("verify", true)]);
    }
    // A successfully processed finish request need not imply a completed turn.
    expected.push(("finish", true));
    assert_eq!(
        results,
        expected
            .into_iter()
            .map(|(n, s)| (n.to_owned(), Some(s)))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        std::fs::read(env.project.path().join("sample.txt")).unwrap(),
        if repair {
            &b"ready\n"[..]
        } else {
            &b"pending\n"[..]
        }
    );
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn events_are_numbered_and_attributed_and_undo_restores_files_and_history() {
    let env = Env::new();
    let server = Server::new(vec![
        call("write", json!({"path":"notes.txt","content":"after"})),
        text("edited"),
    ]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    assert!(
        client
            .ready()
            .engine_version
            .as_deref()
            .is_some_and(|v| !v.is_empty())
    );
    assert_eq!(client.ready().raw["seq"], 1);
    let session = client.ready().session_id.clone();

    let turn = client.send("edit the notes").unwrap();
    let mut seqs = Vec::new();
    let mut cards = 0;
    let reply = loop {
        match next(&mut client) {
            Message::Event(event) => {
                seqs.push(event.seq().expect("every event is numbered"));
                assert_eq!(event.session_id(), Some(session.as_str()));
                if event.kind == "tool_call" {
                    assert_eq!(event.request_id(), Some(turn), "{:?}", event.body);
                }
                if event.kind == "tool_card" {
                    assert!(event.body["label"].is_string() && event.body["call_id"].is_string());
                    cards += 1;
                }
                if event.kind == "tool_result" {
                    assert_eq!(event.body["status"], "ok", "{:?}", event.body);
                    let changed = event.body["changed_paths"][0].as_str().unwrap_or_default();
                    assert!(changed.ends_with("notes.txt"), "{:?}", event.body);
                }
            }
            Message::Response { id, result, .. } if id == turn => break result.unwrap(),
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(reply["text"], "edited");
    assert!(
        seqs.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "{seqs:?}"
    );
    assert_eq!(client.lost_events(), 0);
    assert!(cards > 0, "the engine builds a card for each tool call");
    assert_eq!(
        std::fs::read_to_string(env.project.path().join("notes.txt")).unwrap(),
        "after",
        "{reply}"
    );

    // Review the turn's change, then undo it like `/undo`.
    let listed = client.list_checkpoints(WAIT).unwrap();
    let checkpoint = &listed["checkpoints"][0];
    let checkpoint_turn = checkpoint["turn"].as_u64().unwrap();
    let diff = client
        .checkpoint_diff(checkpoint_turn, "notes.txt", WAIT)
        .unwrap();
    assert!(diff["diff"].as_str().unwrap().contains("after"), "{diff}");
    assert_eq!(
        code(
            client
                .checkpoint_diff(checkpoint_turn, "missing.txt", WAIT)
                .unwrap_err()
        ),
        "not_found"
    );
    let preview = client.call("undo_preview", json!({}), WAIT).unwrap();
    assert_eq!(
        preview["files"]["removed"],
        json!(["notes.txt"]),
        "{preview}"
    );
    assert_eq!(preview["blocked"], Value::Null, "{preview}");
    assert!(env.project.path().join("notes.txt").exists());
    let undone = client.undo(1, WAIT).unwrap();
    assert_eq!(undone["dropped"], preview["messages"], "{undone}");
    assert_eq!(undone["conversation_kept"], false, "{undone}");
    assert!(!env.project.path().join("notes.txt").exists(), "{undone}");
    let history = client
        .call("messages_page", json!({"offset":0,"limit":50}), WAIT)
        .unwrap();
    assert!(
        !history["messages"].to_string().contains("edit the notes"),
        "{history}"
    );
    // Nothing left to undo: the owner reports an empty rewind, as `/undo` does.
    let again = client.undo(1, WAIT).unwrap();
    assert_eq!(
        (again["dropped"].clone(), again["files"].clone()),
        (json!(0), Value::Null)
    );
    assert!(client.call("list_extensions", json!({}), WAIT).unwrap()["mcp"].is_array());
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn reopened_turn_keeps_its_check_and_refuses_to_restore_later_work() {
    let env = Env::new();
    const CHECK: &str = "test \"$(cat a.txt)\" = alpha && test \"$(cat b.txt)\" = beta";
    let server = Server::new(vec![
        call(
            "write",
            json!({"files":[{"path":"a.txt","content":"alpha"},{"path":"b.txt","content":"beta"}]}),
        ),
        call(
            "bash",
            json!({"command":CHECK, "check":true, "check_paths":["a.txt","b.txt"]}),
        ),
        text("Checked both files."),
    ]);
    let launch = launch(&env, &server);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    let session = client.ready().session_id.clone();
    let id = client
        .send("Write a.txt and b.txt, then check their contents")
        .unwrap();
    loop {
        match next(&mut client) {
            Message::Response {
                id: got, result, ..
            } if got == id => {
                result.unwrap();
                break;
            }
            Message::Event(e) if e.kind == "tool_result" => {
                assert_eq!(e.body["status"], "ok", "{:?}", e.body)
            }
            Message::Event(e) if e.kind == "approval_request" => {
                client
                    .approve(
                        e.body["approval_id"].as_str().unwrap(),
                        Decision::Allow,
                        WAIT,
                    )
                    .unwrap();
            }
            Message::Event(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(client.shutdown(WAIT).unwrap().success());
    std::fs::write(env.project.path().join("b.txt"), "later work").unwrap();
    let mut client = Client::connect(&launch, WAIT).unwrap();
    client
        .call("resume", json!({"session_id":session}), WAIT)
        .unwrap();
    let evidence = client
        .call("evidence", json!({"action":"turns"}), WAIT)
        .unwrap();
    let record = &evidence["turns"][0];
    assert_eq!(record["files"].as_array().unwrap().len(), 2, "{record}");
    assert!(
        record["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line.as_str().is_some_and(|line| line.contains(CHECK))),
        "{record}"
    );
    for (path, eligible) in [("b.txt", false), ("a.txt", true)] {
        let params = json!({"session_id":session,"turn":record["turn"],"path":path});
        let diff = client.call("checkpoint_diff", params, WAIT).unwrap();
        assert_eq!(diff["safe_restore"], eligible, "{diff}");
        let restore = client.call("restore_checkpoint_files", json!({"session_id":session,"turn":record["turn"],"files":[{"path":path,"token":diff["token"]}]}), WAIT);
        if eligible {
            restore.unwrap();
        } else {
            assert_eq!(code(restore.unwrap_err()), "conflict");
        }
    }
    assert!(!env.project.path().join("a.txt").exists());
    assert_eq!(
        std::fs::read_to_string(env.project.path().join("b.txt")).unwrap(),
        "later work"
    );
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn saved_settings_apply_by_restarting_into_the_same_session() {
    let env = Env::new();
    let server = Server::new(vec![text("hello")]);
    let launch = launch(&env, &server);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    client.send("hi").unwrap();
    loop {
        if let Message::Response { result, .. } = next(&mut client) {
            result.unwrap();
            break;
        }
    }
    let session = client.state(WAIT).unwrap()["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let saved = client
        .set_setting("harness.max_steps", json!(7), false, WAIT)
        .unwrap();
    assert_eq!(saved["restart_required"], true);
    let mut restarted = client.restart_and_resume(&launch, WAIT).unwrap();
    // The old engine wrote nothing after its last reply, so its handoff holds only its end marker.
    let mut old = Vec::new();
    loop {
        match restarted.handoff.poll(WAIT) {
            HandoffPoll::Message(message) => old.push(message),
            HandoffPoll::Finished => break,
            HandoffPoll::TimedOut => panic!("the old engine never ended: {old:?}"),
        }
    }
    assert!(
        matches!(old.as_slice(), [Message::Disconnected { outstanding }] if outstanding.is_empty()),
        "{old:?}"
    );
    let mut client = restarted.client;
    assert_eq!(client.state(WAIT).unwrap()["session_id"], session.as_str());
    assert_eq!(
        client
            .call("get_settings", json!({"key":"harness.max_steps"}), WAIT)
            .unwrap()["value"],
        7
    );
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn a_session_has_one_writer_process_and_only_an_explicit_fork_copies_it() {
    let env = Env::new();
    let server = Server::new(vec![text("one"), text("two")]);
    let launch = launch(&env, &server);
    let mut owner = Client::connect(&launch, WAIT).unwrap();
    owner.call("send", json!({"text":"first"}), WAIT).unwrap();
    let session = owner.ready().session_id.clone();

    // A second process may read the session, but it never shares the journal writer.
    let mut other = Client::connect(&launch, WAIT).unwrap();
    let listed = other.call("list_sessions", json!({}), WAIT).unwrap();
    let row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["session_id"] == session.as_str())
        .cloned()
        .unwrap();
    assert_eq!(row["open_elsewhere"], true, "{row}");
    assert_eq!(code(other.resume(&session, WAIT).unwrap_err()), "busy");
    // A diagnostic can read the exact journal even when its writer is a different process.
    let dump = other
        .call(
            "session_diagnostic",
            json!({"session_id":session,"action":"dump"}),
            WAIT,
        )
        .unwrap();
    assert_eq!(dump["session_id"], session.as_str());
    let path = dump["path"].as_str().unwrap();
    let report = std::fs::read_to_string(path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(report.contains("first"));
    assert_eq!(
        other
            .call("list_sessions", json!({"include_empty":true}), WAIT)
            .unwrap()["total"],
        2
    );
    let resumed = other
        .call("fork_session", json!({"session_id":session}), WAIT)
        .unwrap();
    assert_eq!(resumed["forked_from"], session.as_str(), "{resumed}");
    assert_ne!(resumed["session_id"], session.as_str());
    assert_eq!(
        code(
            other
                .call("delete_session", json!({"session_id": session}), WAIT)
                .unwrap_err()
        ),
        "busy",
        "a journal another writer holds is not deleted"
    );

    // The owner keeps writing its session undisturbed.
    assert_eq!(
        owner.call("send", json!({"text":"second"}), WAIT).unwrap()["text"],
        "two"
    );
    assert!(other.shutdown(WAIT).unwrap().success());
    assert!(owner.shutdown(WAIT).unwrap().success());
}

#[test]
fn an_engine_whose_stdout_is_not_read_queues_events_without_loss() {
    use std::io::{BufRead, BufReader, Write};
    let env = Env::new();
    // ~900 KiB of non-repeating text (under the provider's 1 MiB line limit; the repetition guard
    // discards cyclic text). The delta and the reply together far exceed the pipe buffer.
    let mut state = 1u64;
    let answer: String = (0..900 * 1024)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            char::from(b'a' + ((state >> 33) % 26) as u8)
        })
        .collect();
    let server = Server::new(vec![text(&answer)]);
    // Drive the raw process: a client-side reader thread would drain the pipe and hide the
    // engine's own backpressure handling.
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_dial"))
        .args([
            "rpc",
            "--endpoint",
            &server.url,
            "--model",
            "scripted",
            "--sandbox",
            "off",
        ])
        .env("DIAL_HOME", env.home.path())
        .current_dir(env.project.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"id":1,"method":"send","params":{"text":"say a lot"}})
    )
    .unwrap();
    writeln!(stdin, "{}", json!({"id":2,"method":"state","params":{}})).unwrap();
    stdin.flush().unwrap();
    server.wait_for_request(WAIT).expect("inference");
    // Nobody reads stdout while the engine produces the turn.
    std::thread::sleep(Duration::from_secs(2));
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut streamed = String::new();
    let mut seqs = Vec::new();
    let mut replies = std::collections::BTreeMap::new();
    while replies.len() < 2 {
        let line = lines.next().expect("engine output ended early").unwrap();
        let frame: Value = serde_json::from_str(&line).unwrap();
        if frame["event"].is_string() {
            seqs.push(frame["seq"].as_u64().expect("numbered event"));
            if frame["event"] == "text" {
                streamed.push_str(frame["delta"].as_str().unwrap());
            }
        } else if let Some(id) = frame["id"].as_u64() {
            replies.insert(id, frame);
        }
    }
    assert!(
        streamed == answer,
        "streamed text arrives intact and in order ({} bytes)",
        streamed.len()
    );
    assert_eq!(
        replies[&1]["result"]["text"].as_str().map(str::len),
        Some(answer.len())
    );
    assert!(
        replies[&2]["result"].is_object() || replies[&2]["error"]["code"] == "busy",
        "{}",
        replies[&2]
    );
    assert_eq!(seqs.first(), Some(&1), "ready is the first event");
    assert!(
        seqs.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "{seqs:?}"
    );
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn attached_cli_displays_the_owner_reply_and_detaches_without_stopping_it() {
    use dial::platform::terminal;
    use std::time::Instant;
    let env = Env::new();
    let server = Server::new(vec![text("original-reply"), text("attached-reply")]);
    let mut owner = Client::connect(&launch(&env, &server), WAIT).unwrap();
    owner
        .call("send", json!({"text":"original-prompt"}), WAIT)
        .unwrap();
    let (mut master, slave) = terminal::open(32, 120).unwrap();
    let mut input = master.try_clone().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dial"));
    cmd.args(["attach", &owner.ready().session_id])
        .current_dir(env.project.path())
        .env("DIAL_HOME", env.home.path())
        .env("TERM", "xterm-256color")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    terminal::controlling_child(&mut cmd);
    let mut viewer = cmd.spawn().unwrap();
    let mut terminal = vt100::Parser::new(
        std::num::NonZeroU16::new(32).unwrap(),
        std::num::NonZeroU16::new(120).unwrap(),
        0,
    );
    let mut wait_for = |needle: &str| {
        let deadline = Instant::now() + WAIT;
        let mut buf = [0; 8192];
        loop {
            match master.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => terminal.process(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20))
                }
                Err(e) => panic!("PTY: {e}"),
            }
            if terminal.screen().contents().contains(needle) {
                return;
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        panic!(
            "missing {needle:?} on screen:\n{}",
            terminal.screen().contents()
        );
    };
    wait_for("original-reply");
    input.write_all(b"continue-from-cli\r").unwrap();
    wait_for("attached-reply");
    input.write_all(b"\x03").unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        // A real terminal keeps consuming output during teardown; tcsetattr can wait for it.
        let mut tail = [0; 8192];
        if let Ok(n) = master.read(&mut tail) {
            terminal.process(&tail[..n]);
        }
        if let Some(status) = viewer.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "detach timed out:\n{}",
            terminal.screen().contents()
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        owner
            .call("messages", json!({}), WAIT)
            .unwrap()
            .to_string()
            .contains("continue-from-cli")
    );
}

/// Starts a background job that finishes only once `go` exists, and ends the turn while it runs.
fn turn_leaving_a_job(env: &Env, server: &Server, interactive: bool) -> Client {
    // `Env` turns every integration off, background jobs included.
    let config = env.home.path().join("config.toml");
    let saved = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        saved.replace("integrations = []", "integrations = [\"bg\"]"),
    )
    .unwrap();
    let launch = launch(env, server)
        .args(["--approval", "yolo"])
        .interactive(interactive);
    let mut client = Client::connect(&launch, WAIT).unwrap();
    let reply = client
        .call("send", json!({"text":"build it and report"}), WAIT)
        .unwrap();
    assert_eq!(reply["text"], "the build is running", "{reply}");
    let last = server.requests.lock()[1]["messages"].to_string();
    assert!(!last.contains("cannot run command in background"), "{last}");
    client
}

fn job_until_go() -> Value {
    call(
        "bash",
        json!({"command":"while [ ! -e go ]; do sleep 0.05; done; echo built-$((40+2))","background":true}),
    )
}

#[test]
fn a_job_finishing_after_the_turn_continues_the_task_for_an_interactive_client() {
    let env = Env::new();
    let server = Server::new(vec![
        job_until_go(),
        text("the build is running"),
        text("the build passed"),
    ]);
    let mut client = turn_leaving_a_job(&env, &server, true);
    // A job that is merely running must not start a turn.
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(server.requests.lock().len(), 2);

    std::fs::write(env.project.path().join("go"), "").unwrap();
    let mut started = false;
    let done = loop {
        if let Message::Event(event) = next(&mut client) {
            match event.kind.as_str() {
                // The prompt's own admission is still queued here; it carries its request id.
                "run_started" if event.body["request_id"].is_null() => started = true,
                "collaboration_turn" => break event.body,
                _ => {}
            }
        }
    };
    assert!(started, "clients show the turn as running from run_started");
    assert_eq!(done["outcome"], "completed", "{done}");
    assert_eq!(done["result"]["text"], "the build passed", "{done}");
    let requests = server.requests.lock().clone();
    assert_eq!(requests.len(), 3, "one finished job starts one turn");
    assert!(requests[2]["messages"].to_string().contains("built-42"));
    // The wake is not a prompt: clients see only what the user typed as user messages.
    let messages = client.call("messages", json!({}), WAIT).unwrap();
    assert!(messages.to_string().contains("the build passed"));
    let typed: Vec<_> = messages["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user" && !dial_client::is_harness_message(m))
        .map(|m| m["content"].clone())
        .collect();
    assert_eq!(typed, [json!("build it and report")]);
    assert_eq!(
        client.call("state", json!({}), WAIT).unwrap()["busy"],
        false
    );
}

#[test]
fn a_finished_job_waits_for_the_next_prompt_without_an_interactive_client_or_after_abort() {
    for interactive in [false, true] {
        let env = Env::new();
        let server = Server::new(vec![
            job_until_go(),
            text("the build is running"),
            text("next answer"),
        ]);
        let mut client = turn_leaving_a_job(&env, &server, interactive);
        if interactive {
            client.call("abort", json!({}), WAIT).unwrap();
            // The stop outlasts a later request, which clears the interrupt flag.
            std::thread::sleep(Duration::from_millis(500));
            client
                .call("set_thinking", json!({"level":"default"}), WAIT)
                .unwrap();
        }
        std::fs::write(env.project.path().join("go"), "").unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(server.requests.lock().len(), 2, "interactive={interactive}");
        let reply = client
            .call("send", json!({"text":"and now?"}), WAIT)
            .unwrap();
        assert_eq!(reply["text"], "next answer");
        assert!(
            server.requests.lock()[2]["messages"]
                .to_string()
                .contains("built-42"),
            "the result still reaches the next request"
        );
    }
}

#[test]
fn attached_prompt_continues_original_session_with_approval_on_owner() {
    let env = Env::new();
    ask_before_writes(&env);
    let server = Server::new(vec![
        text("first answer"),
        call("write", json!({"path":"result.txt","content":"approved"})),
        text("continued"),
    ]);
    let launch = launch(&env, &server);
    let mut owner = Client::connect(&launch, WAIT).unwrap();
    let mut viewer = Client::connect(&launch, WAIT).unwrap();
    let session = owner.ready().session_id.clone();
    owner
        .call("send", json!({"text":"first prompt"}), WAIT)
        .unwrap();
    let before = viewer.call("messages", json!({}), WAIT).unwrap();
    let prompt = json!({"session_id":session,"text":"write the result"});
    let foreign_project = tempfile::tempdir().unwrap();
    let mut outsider =
        Client::connect(&launch.clone().current_dir(foreign_project.path()), WAIT).unwrap();
    assert_eq!(
        code(
            outsider
                .call("send_attached_prompt", prompt.clone(), WAIT)
                .unwrap_err()
        ),
        "refused"
    );
    assert_eq!(
        viewer.call("send_attached_prompt", prompt, WAIT).unwrap(),
        json!({"session_id":session,"queued":true})
    );
    let approval = loop {
        if let Message::Event(e) = next(&mut owner)
            && let Some(a) = e.approval()
        {
            break a;
        }
    };
    assert!(!env.project.path().join("result.txt").exists());
    assert_eq!(
        code(
            viewer
                .approve(&approval.approval_id, Decision::Allow, WAIT)
                .unwrap_err()
        ),
        "not_pending"
    );
    owner
        .approve(&approval.approval_id, Decision::Allow, WAIT)
        .unwrap();
    loop {
        if let Message::Event(e) = next(&mut owner)
            && e.kind == "collaboration_turn"
        {
            assert_eq!(e.body["result"]["text"], "continued", "{}", e.body);
            break;
        }
    }
    let messages = owner.call("messages", json!({}), WAIT).unwrap();
    for text in [
        "first prompt",
        "first answer",
        "write the result",
        "continued",
    ] {
        assert!(messages.to_string().contains(text));
    }
    assert_eq!(viewer.call("messages", json!({}), WAIT).unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(env.project.path().join("result.txt")).unwrap(),
        "approved"
    );
}

#[test]
fn native_peer_board_and_human_mail_are_session_bound_even_during_inference() {
    let env = Env::new();
    let server = Server::new(vec![json!({"wait_for_interrupt":true})]);
    let launch = launch(&env, &server);
    let mut sender = Client::connect(&launch, WAIT).unwrap();
    let mut recipient = Client::connect(&launch, WAIT).unwrap();
    let from = sender.ready().session_id.clone();
    let old = recipient.ready().session_id.clone();
    let board = |client: &mut Client, session: &str| {
        client
            .call("list_peers", json!({"session_id":session}), WAIT)
            .unwrap()
    };
    let old_peer = board(&mut sender, &from)["rows"][0]["id"].clone();
    let session = recipient.call("new_session", json!({}), WAIT).unwrap()["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let roster = board(&mut sender, &from);
    assert_eq!(roster["rows"].as_array().unwrap().len(), 1, "{roster}");
    let live = &roster["rows"][0]["id"];
    assert_ne!(live, &old_peer);
    let my_peer = board(&mut recipient, &session)["rows"][0]["id"].clone();
    for (method, params, expected) in [
        ("list_peers", json!({}), "invalid_params"),
        ("list_peers", json!({"session_id":old}), "conflict"),
        (
            "send_peer_message",
            json!({"session_id":old,"to":my_peer,"text":"stale"}),
            "conflict",
        ),
        (
            "send_peer_message",
            json!({"session_id":session,"to":"../fake","text":"invalid"}),
            "refused",
        ),
        (
            "send_peer_message",
            json!({"session_id":session,"to":live,"text":"self"}),
            "refused",
        ),
    ] {
        assert_eq!(
            code(recipient.call(method, params, WAIT).unwrap_err()),
            expected
        );
    }
    assert_eq!(
        code(
            sender
                .call(
                    "send_peer_message",
                    json!({"session_id":from,"to":old_peer,"text":"departed"}),
                    WAIT
                )
                .unwrap_err()
        ),
        "refused"
    );
    // Sharing a Dial home must not let a different project inspect or write this inbox.
    let foreign_project = tempfile::tempdir().unwrap();
    let mut outsider =
        Client::connect(&launch.clone().current_dir(foreign_project.path()), WAIT).unwrap();
    let foreign = outsider.ready().session_id.clone();
    assert_eq!(board(&mut outsider, &foreign)["rows"], json!([]));
    assert_eq!(
        code(
            outsider
                .call(
                    "send_peer_message",
                    json!({"session_id":foreign,"to":live,"text":"cross-project"}),
                    WAIT,
                )
                .unwrap_err()
        ),
        "refused"
    );
    assert!(outsider.shutdown(WAIT).unwrap().success());
    assert!(server.requests.lock().is_empty());

    sender.request("send", json!({"text":"wait"})).unwrap();
    server.wait_for_request(WAIT).expect("turn owns the agent");
    let text = "Human message\nwith the entire second line";
    let receipt = sender
        .call(
            "send_peer_message",
            json!({"session_id":from,"to":live,"text":text}),
            WAIT,
        )
        .unwrap();
    assert_eq!(receipt, json!({"session_id":from,"to":live,"queued":true}));
    let sent = &board(&mut sender, &from)["rows"][0]["messages"][0];
    assert_eq!(
        (
            sent["by_user"].as_bool(),
            sent["outgoing"].as_bool(),
            sent["text"].as_str()
        ),
        (Some(true), Some(true), Some(text))
    );
    // Inspecting the same inbox twice does not consume the letter or start a turn.
    for _ in 0..2 {
        let incoming = board(&mut recipient, &session);
        assert_eq!(incoming["queued"], 1);
        let msg = &incoming["rows"][0]["messages"][0];
        assert_eq!(msg["text"], text);
        assert_eq!(msg["unread"], true);
        assert_eq!(msg["outgoing"], false);
    }
    assert_eq!(server.requests.lock().len(), 1);
    sender.kill().unwrap();
    // Let the single-threaded fixture finish serving the interrupted sender.
    server.stopped.send(()).unwrap();
    let turn = recipient.send("read queued mail").unwrap();
    let mut deliveries = Vec::new();
    loop {
        match next(&mut recipient) {
            Message::Event(event) if event.body.get("received_message").is_some() => {
                assert_eq!(event.kind, "notice");
                assert_eq!(event.session_id(), Some(session.as_str()));
                assert_eq!(event.request_id(), Some(turn));
                assert_eq!(
                    event.body["message"],
                    format!(
                        "Project peer {} sent a coordination message.",
                        my_peer.as_str().unwrap()
                    )
                );
                deliveries.push(event.body["received_message"].clone());
            }
            Message::Event(_) => {}
            Message::Response { id, result, .. } if id == turn => {
                result.unwrap();
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(deliveries, [json!({"from":my_peer,"text":text})]);
    assert!(recipient.shutdown(WAIT).unwrap().success());
}

#[test]
fn native_export_snapshots_the_active_branch_while_a_reply_is_streaming() {
    let env = Env::new();
    let server = Server::new(vec![
        json!({"split_after_release":["The unfinished ", "reply."]}),
    ]);
    let mut client = Client::connect(&launch(&env, &server), WAIT).unwrap();
    let session = client.ready().session_id.clone();
    let turn = client.send("Keep <this prompt> in the export.").unwrap();
    loop {
        match next(&mut client) {
            Message::Event(event) if event.kind == "text" => break,
            Message::Event(_) => {}
            other => panic!("turn settled before the export snapshot: {other:?}"),
        }
    }

    let output = |path: &str| env.project.path().join(path);
    std::fs::create_dir(output("notes")).unwrap();
    for (format, path, prompt, header) in [
        ("markdown", "notes/chat.md", "<this prompt>", "# "),
        (
            "html",
            "chat.html",
            "&lt;this prompt&gt;",
            "<!doctype html>",
        ),
    ] {
        let params = json!({"format":format,"path":path,"session_id":session});
        assert_eq!(
            client.call("export", params.clone(), WAIT).unwrap(),
            json!({"path":path,"format":format})
        );
        let transcript = std::fs::read_to_string(output(path)).unwrap();
        assert!(transcript.starts_with(header), "{transcript}");
        assert!(transcript.contains(prompt), "{transcript}");
        assert!(!transcript.contains("The unfinished"), "{transcript}");
        assert!(client.call("export", params, WAIT).is_err());
        assert_eq!(std::fs::read_to_string(output(path)).unwrap(), transcript);
    }
    for (params, expected) in [
        (
            json!({"path":"wrong.html","session_id":"stale-session"}),
            "conflict",
        ),
        (json!({"path":"../escaped.html"}), "invalid_params"),
    ] {
        assert_eq!(
            code(client.call("export", params, WAIT).unwrap_err()),
            expected
        );
    }
    assert!(!output("wrong.html").exists());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(env.home.path(), output("outside")).unwrap();
        assert_eq!(
            code(
                client
                    .call("export", json!({"path":"outside/escaped.html"}), WAIT)
                    .unwrap_err()
            ),
            "invalid_params"
        );
        assert!(!env.home.path().join("escaped.html").exists());
    }
    let state = client.call("state", json!({}), WAIT).unwrap();
    assert_eq!(state["busy"], true);
    assert_eq!(state["session_id"], session);

    server.release_stalled_response();
    loop {
        match next(&mut client) {
            Message::Response { id, result, .. } if id == turn => {
                assert_eq!(result.unwrap()["text"], "The unfinished reply.");
                break;
            }
            Message::Event(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    let settled = client.call("export", json!({}), WAIT).unwrap();
    assert_eq!(
        settled,
        json!({"path":format!("dial-session-{session}.html"),"format":"html"})
    );
    assert!(
        std::fs::read_to_string(output(settled["path"].as_str().unwrap()))
            .unwrap()
            .contains("The unfinished reply.")
    );
    assert!(client.shutdown(WAIT).unwrap().success());
}

#[test]
fn isolated_text_generation_has_no_session_tools_or_project_inputs() {
    let env = Env::new();
    let server = Server::new(vec![text("Only a draft")]);
    std::fs::write(
        env.home.path().join("config.toml"),
        format!(
            "provider='endpoint'\nmodel='scripted'\n[endpoint]\nbase_url='{}'\n",
            server.url
        ),
    )
    .unwrap();
    std::fs::write(
        env.project.path().join("AGENTS.md"),
        "private project context",
    )
    .unwrap();
    let launch = Launch::new(env!("CARGO_BIN_EXE_dial"))
        .arg("--text-generation")
        .env("DIAL_HOME", env.home.path())
        .current_dir(env.project.path());
    let mut client = Client::connect(&launch, WAIT).unwrap();
    assert!(client.ready().session_id.is_empty());
    for method in ["send", "new_session", "auth_providers", "login"] {
        assert!(!client.supports(method));
    }
    for invalid in [
        json!({"prompt":" "}),
        json!({"prompt":"a".repeat(32769)}),
        json!({"prompt":"ok", "tools":[]}),
    ] {
        assert_eq!(
            code(client.call("generate_text", invalid, WAIT).unwrap_err()),
            "invalid_params"
        );
    }
    let id = client
        .request("generate_text", json!({"prompt":"Write a draft"}))
        .unwrap();
    let mut streamed = String::new();
    loop {
        match next(&mut client) {
            Message::Event(event) if event.kind == "text" => {
                streamed.push_str(event.body["delta"].as_str().unwrap())
            }
            Message::Response {
                id: response,
                result,
                ..
            } => {
                assert_eq!(response, id);
                assert_eq!(result.unwrap()["text"], "Only a draft");
                break;
            }
            other => panic!("unexpected generation event {other:?}"),
        }
    }
    assert_eq!(streamed, "Only a draft");
    assert!(client.shutdown(WAIT).unwrap().success());
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]["messages"],
        json!([{"role":"user", "content":"Write a draft"}])
    );
    assert_eq!(requests[0]["tools"], json!([]));
}
