//! End-to-end tests against a scripted server (`fake.rs`) running as a real child process: the test
//! binary re-executes itself with [`fake::ENV`] set and runs the `fake_server` test below as the server.

use super::*;
use crate::tools::integrations::ext::{EXTENSION_API_VERSION, LifecycleEvent, ToolContext};
use crate::tools::testkit;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// The server entry point. A normal test run (variable unset) does nothing.
#[test]
fn fake_server() {
    if let Ok(flags) = std::env::var(fake::ENV) {
        fake::run(&flags);
    }
}

pub(super) fn fake_config(flags: &str, timeout_secs: u64) -> McpServerConfig {
    McpServerConfig {
        program: std::env::current_exe().unwrap(),
        args: [
            "--exact",
            "tools::integrations::mcp::tests::fake_server",
            "--nocapture",
            "--test-threads=1",
        ]
        .map(String::from)
        .to_vec(),
        env: BTreeMap::from([(fake::ENV.to_owned(), flags.to_owned())]),
        timeout_secs,
        lifecycle_hooks: vec![],
        url: None,
        ..McpServerConfig::default()
    }
}

pub(super) fn config_with(servers: Vec<(&str, McpServerConfig)>) -> Config {
    Config {
        mcp: servers
            .into_iter()
            .map(|(name, server)| (name.to_owned(), server))
            .collect(),
        ..Config::default()
    }
}

fn load_fake() -> McpLoad {
    let loaded = load(&config_with(vec![("fake", fake_config("", 30))]));
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    loaded
}

/// Every tool the loaded servers offer, synced the way the registry mounts them.
fn tools_of(loaded: &McpLoad) -> Vec<Arc<dyn Tool>> {
    loaded.live.offered_tools()
}

fn tool(loaded: &McpLoad, name: &str) -> Arc<dyn Tool> {
    tools_of(loaded)
        .into_iter()
        .find(|t| t.name() == name)
        .unwrap_or_else(|| panic!("no tool {name}"))
}

fn call(loaded: &McpLoad, name: &str, args: Value) -> crate::runtime::tool_output::ToolOutput {
    let (_dir, workspace) = testkit::workspace();
    let config = Config::default();
    tool(loaded, name).call(
        &ToolContext {
            workspace: &workspace,
            config: &config,
            mutation_authorizer: None,
            confirm: None,
        },
        &args,
    )
}

#[test]
fn warm_stdio_catalog_defers_launch_and_revalidates_before_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("launches");
    let mut server = fake_config("", 30);
    server
        .env
        .insert(fake::LAUNCH_LOG_ENV.into(), marker.to_str().unwrap().into());
    let mut config = config_with(vec![("fake", server)]);
    config.project_root = dir.path().to_path_buf();
    config.user_dir = dir.path().join("private");
    let startup = || load_with_mode(&config, CONNECT_TIMEOUT, true);
    let launches = || std::fs::read_to_string(&marker).unwrap();

    let cold = startup();
    let name = "mcp__fake__echo";
    let schema = tool(&cold, name).schema();
    assert_eq!(launches(), "launch\n");
    drop(cold);

    let warm = startup();
    assert_eq!(tool(&warm, name).schema(), schema);
    assert!(tool(&warm, name).needs_approval(&json!({})));
    assert!(warm.sessions[0].current().is_none());
    let (_dir, workspace) = testkit::workspace();
    let inventory = warm.inventory_tool(&config).call(
        &ToolContext {
            workspace: &workspace,
            config: &config,
            mutation_authorizer: None,
            confirm: None,
        },
        &json!({"action":"list"}),
    );
    assert_eq!(
        inventory.data.unwrap()["servers"][0]["status"],
        "not_started"
    );
    assert_eq!(launches(), "launch\n");
    for _ in 0..2 {
        let result = call(&warm, name, json!({"text":"hello"}));
        assert!(!result.is_error, "{}", result.text);
    }
    assert_eq!(launches(), "launch\nlaunch\n");
    drop(warm);

    let path = startup_cache::path(
        "fake",
        &config.mcp["fake"],
        &config.project_root,
        &config.user_dir,
    )
    .unwrap();
    let mut tools = startup_cache::read(&path).unwrap();
    tools
        .iter_mut()
        .find(|tool| tool.name == "echo")
        .unwrap()
        .description
        .push_str(" stale");
    startup_cache::update(&path, &tools, true);
    let stale = startup();
    let refused = call(&stale, name, json!({"text":"hello"}));
    assert!(
        refused.is_error && refused.text.contains("definition changed"),
        "{}",
        refused.text
    );
    assert_eq!(
        refused.execution.integration.unwrap().dispatch,
        crate::runtime::integration::DispatchState::NotDispatched
    );
    assert_eq!(tool(&stale, name).schema(), schema);
}

#[test]
fn temporary_connections_preserve_project_and_oauth_identity() {
    let root = tempfile::tempdir().unwrap();
    let user = tempfile::tempdir().unwrap();
    let config = Config {
        project_root: root.path().to_path_buf(),
        user_dir: user.path().to_path_buf(),
        mcp: BTreeMap::from([("unrelated".into(), fake_config("", 30))]),
        ..Default::default()
    };
    let specs = BTreeMap::from([("temporary".into(), fake_config("", 30))]);
    let loaded = connect_extra(&specs, &config);
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    assert_eq!(loaded.sessions.len(), 1);
    let session = &loaded.sessions[0];
    assert_eq!(session.name(), "temporary");
    assert_eq!(session.root, config.project_root);
    assert_eq!(session.user_dir, config.user_dir);
    assert!(config.mcp.contains_key("unrelated"));
    assert!(!config.mcp.contains_key("temporary"));
}

/// A relative `cwd` runs a stdio server in the project root, not in Dial's working directory
/// (they differ under `-C`). The wrapper only starts the real server when it sees the marker that
/// exists in the project root alone.
#[cfg(unix)]
#[test]
fn relative_stdio_cwd_resolves_against_the_project_root() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("project-marker"), "").unwrap();
    assert!(
        !std::env::current_dir()
            .unwrap()
            .join("project-marker")
            .exists()
    );
    let fake = fake_config("", 30);
    let mut args = vec![
        "-c".to_owned(),
        r#"test -f project-marker || exit 3; exec "$0" "$@""#.to_owned(),
        fake.program.display().to_string(),
    ];
    args.extend(fake.args.iter().cloned());
    let wrapped = |cwd: Option<&str>| McpServerConfig {
        program: PathBuf::from("/bin/sh"),
        args: args.clone(),
        cwd: cwd.map(PathBuf::from),
        ..fake.clone()
    };
    let config = Config {
        project_root: root.path().to_path_buf(),
        ..Default::default()
    };

    let specs = BTreeMap::from([("relative".into(), wrapped(Some(".")))]);
    let loaded = connect_extra(&specs, &config);
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    assert!(!tools_of(&loaded).is_empty());

    let specs = BTreeMap::from([("unset".into(), wrapped(None))]);
    let loaded = connect_extra(&specs, &config);
    assert!(
        tools_of(&loaded).is_empty(),
        "without cwd the server runs in Dial's directory"
    );
}

#[test]
fn explicit_health_check_connects_disabled_server_without_enabling_it() {
    let mut server = fake_config("", 30);
    server.enabled = false;
    let config = config_with(vec![("disabled", server.clone())]);
    assert!(catalog::check(&config, "disabled", &server).unwrap() > 0);
    assert!(!server.enabled);
    assert!(!config.mcp["disabled"].enabled);
}

#[test]
fn handshake_follows_every_page_and_exposes_prefixed_tools() {
    let loaded = load_fake();
    let names: BTreeSet<_> = tools_of(&loaded)
        .iter()
        .map(|t| t.name().to_owned())
        .collect();
    // The second `a?b` tool takes a suffix of its own identity (`fake`, `a.b`), not a counter.
    let collided = format!("a_b_{}", super::names::identity_digest("fake", "a.b"));
    let expected: BTreeSet<_> = [
        "echo",
        "plain",
        "fail",
        "mixed",
        "slow",
        "die",
        "pid",
        "a_b",
        collided.as_str(),
        "big",
        "pong",
        "bare",
    ]
    .iter()
    .map(|n| format!("mcp__fake__{n}"))
    .collect();
    assert_eq!(
        names, expected,
        "tools from all three pages, colliding names disambiguated"
    );

    let echo = tool(&loaded, "mcp__fake__echo").schema();
    assert_eq!(echo["function"]["name"], "mcp__fake__echo");
    assert_eq!(echo["function"]["description"], "fake: fake tool echo");
    assert_eq!(
        echo["function"]["parameters"]["properties"]["text"]["type"],
        "string"
    );
    // Missing description and inputSchema fall back to defaults.
    let bare = tool(&loaded, "mcp__fake__bare").schema();
    assert_eq!(bare["function"]["description"], "fake: MCP tool `bare`");
    assert_eq!(bare["function"]["parameters"], json!({"type": "object"}));
}

#[test]
fn malformed_tool_arguments_are_rejected_without_remote_effects() {
    let loaded = load_fake();
    for args in [
        Value::Null,
        json!([]),
        json!("text"),
        json!(42),
        json!(true),
    ] {
        let output = call(&loaded, "mcp__fake__echo", args);
        assert!(output.is_error);
        assert!(output.text.contains("must be a JSON object"));
        assert_eq!(
            output.execution.effects,
            crate::runtime::execution::Effects::None
        );
    }
    let output = call(&loaded, "mcp__fake__echo", json!({"text": "still works"}));
    assert!(!output.is_error);
    assert!(output.text.contains("still works"));
}

#[test]
fn server_read_only_hints_never_bypass_approval() {
    let loaded = load_fake();
    let approval = |name: &str| tool(&loaded, name).needs_approval(&json!({}));
    assert!(
        approval("mcp__fake__echo"),
        "server hint is not an operator permission"
    );
    assert!(
        approval("mcp__fake__pid"),
        "server hint is not an operator permission"
    );
    assert!(approval("mcp__fake__plain"), "no annotations");
    assert!(approval("mcp__fake__fail"), "readOnlyHint false");
    assert!(approval("mcp__fake__bare"), "no schema, no annotations");
}

#[test]
fn declared_read_only_tools_are_effect_free_external_reads_but_still_need_approval() {
    use crate::tools::integrations::ext::Concurrency;
    use crate::tools::surface::resources::external_read;
    let loaded = load_fake();
    let (_dir, workspace) = testkit::workspace();
    let echo = tool(&loaded, "mcp__fake__echo");
    assert!(
        echo.needs_approval(&json!({})),
        "scheduling never grants permission"
    );
    assert_eq!(echo.concurrency(&json!({})), Concurrency::Shared);
    assert!(!echo.may_modify_workspace(&json!({})));
    assert!(external_read(echo.as_ref(), &json!({})));
    let footprint = echo.resources(&workspace, &json!({})).unwrap();
    assert!(footprint.reads.is_empty() && footprint.writes.is_empty());
    for name in ["mcp__fake__plain", "mcp__fake__fail", "mcp__fake__bare"] {
        let other = tool(&loaded, name);
        assert_eq!(
            other.concurrency(&json!({})),
            Concurrency::Exclusive,
            "{name}"
        );
        assert!(other.may_modify_workspace(&json!({})), "{name}");
        assert!(other.resources(&workspace, &json!({})).is_none(), "{name}");
        assert!(!external_read(other.as_ref(), &json!({})), "{name}");
    }
    // A stale catalog revokes the class together with the hint.
    loaded.sessions[0].on_signal(Signal::ToolsChanged);
    *loaded.sessions[0].catalog_retry.lock() = Some(Instant::now() + Duration::from_secs(1));
    assert_eq!(echo.concurrency(&json!({})), Concurrency::Exclusive);
    assert!(echo.resources(&workspace, &json!({})).is_none());
    assert!(!external_read(echo.as_ref(), &json!({})));
}

#[test]
fn extension_version_and_mcp_lifecycle_config_default() {
    assert_eq!(EXTENSION_API_VERSION, 1);
    let server: McpServerConfig = serde_json::from_value(json!({"program": "server"})).unwrap();
    assert!(server.lifecycle_hooks.is_empty());
}

#[test]
fn mcp_lifecycle_hooks_are_opt_in_and_do_not_bypass_approval() {
    let mut server = fake_config("", 30);
    server.lifecycle_hooks = vec!["tool_finished".into()];
    let loaded = load(&config_with(vec![("fake", server)]));
    let plain = tool(&loaded, "mcp__fake__plain");
    assert_eq!(plain.lifecycle_hooks().len(), 1);
    assert_eq!(plain.lifecycle_hooks()[0], "tool_finished");
    assert_eq!(plain.extension_api_version(), EXTENSION_API_VERSION);
    assert!(plain.needs_approval(&json!({"sensitive": "argument"})));

    plain.on_lifecycle_event(&LifecycleEvent {
        event: "tool_started".into(),
        session_id: Some("session".into()),
        turn_id: Some("turn".into()),
        tool_name: Some(plain.name().into()),
        is_error: None,
    });
    plain.on_lifecycle_event(&LifecycleEvent {
        event: "tool_finished".into(),
        session_id: Some("session".into()),
        turn_id: Some("turn".into()),
        tool_name: Some(plain.name().into()),
        is_error: Some(false),
    });
    assert!(plain.needs_approval(&json!({"sensitive": "argument"})));
}

#[test]
fn results_map_text_errors_and_other_content() {
    let loaded = load_fake();
    let echoed = call(&loaded, "mcp__fake__echo", json!({"text": "hello"}));
    assert!(!echoed.is_error);
    assert_eq!(echoed.text, "echo: hello");

    let failed = call(&loaded, "mcp__fake__fail", json!({}));
    assert!(failed.is_error);
    assert_eq!(failed.text, "it broke");

    let mixed = call(&loaded, "mcp__fake__mixed", json!({}));
    assert_eq!(
        mixed.text,
        "caption\n[image content, image/png, not shown]\n[resource: file:///r.txt]\nresource body"
    );

    let big = call(&loaded, "mcp__fake__big", json!({}));
    assert!(!big.is_error);
    assert!(
        big.text.len() < 70 * 1024 && big.text.contains("[output truncated"),
        "{}",
        big.text.len()
    );

    // An explicit empty object is valid for tools without parameters.
    assert_eq!(
        call(&loaded, "mcp__fake__bare", json!({})).text,
        "bare args: {}"
    );
}

#[test]
fn server_noise_is_ignored_and_server_pings_are_answered() {
    // The fake prints a non-JSON line, a notification and a ping before answering `initialize`.
    let loaded = load_fake();
    assert_eq!(
        call(&loaded, "mcp__fake__pong", json!({})).text,
        "ping answered: true"
    );
}

#[test]
fn a_call_that_never_returns_times_out_and_the_server_stays_usable() {
    let loaded = load(&config_with(vec![("fake", fake_config("", 1))]));
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    let started = Instant::now();
    let slow = call(&loaded, "mcp__fake__slow", json!({}));
    assert!(slow.is_error);
    assert_eq!(
        slow.execution.effects,
        crate::runtime::execution::Effects::Unknown
    );
    assert!(
        slow.text.contains("did not answer `tools/call` within 1s"),
        "{}",
        slow.text
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(
        call(&loaded, "mcp__fake__echo", json!({"text": "after"})).text,
        "echo: after"
    );
}

#[test]
fn a_server_that_dies_mid_session_yields_clear_errors_without_hanging() {
    let loaded = load(&config_with(vec![("fake", fake_config("", 30))]));
    let started = Instant::now();
    let died = call(&loaded, "mcp__fake__die", json!({}));
    assert!(died.is_error);
    assert_eq!(
        died.execution.effects,
        crate::runtime::execution::Effects::Unknown
    );
    assert!(
        died.text.contains("MCP server `fake` is not running"),
        "{}",
        died.text
    );
    assert!(
        died.text.contains("fatal: kaboom"),
        "server stderr is quoted: {}",
        died.text
    );

    let later = call(&loaded, "mcp__fake__echo", json!({"text": "x"}));
    assert!(!later.is_error, "reconnected on demand: {}", later.text);
    assert_eq!(later.text, "echo: x");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "reconnected, not stuck at the 30s request timeout"
    );
}

#[test]
fn stdio_reconnect_restores_a_fresh_catalog_without_another_tool_call() {
    let loaded = load_fake();
    let session = &loaded.sessions[0];
    let previous = session.health().generation;
    let died = call(&loaded, "mcp__fake__die", json!({}));
    assert!(died.is_error, "{}", died.text);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let health = session.health();
        if health.generation > previous && health.catalog == CatalogFreshness::Fresh {
            assert_eq!(health.connection, ConnectionHealth::Connected);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "background reconnect did not recover: {health:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let echo = call(&loaded, "mcp__fake__echo", json!({"text":"new process"}));
    assert!(!echo.is_error, "{}", echo.text);
    assert_eq!(echo.text, "echo: new process");
}

#[test]
fn dropping_the_tools_kills_the_server_process() {
    let loaded = load_fake();
    let pid: u32 = call(&loaded, "mcp__fake__pid", json!({}))
        .text
        .parse()
        .unwrap();
    assert!(crate::platform::process::alive(pid), "server is running");
    drop(loaded);
    let deadline = Instant::now() + Duration::from_secs(5);
    while crate::platform::process::alive(pid) {
        assert!(Instant::now() < deadline, "server {pid} outlived its tools");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn cancelling_before_send_never_invokes_the_remote_tool() {
    let loaded = load_fake();
    let pid = call(&loaded, "mcp__fake__pid", json!({})).text;
    let (_dir, workspace) = testkit::workspace();
    let config = Config::default();
    let cancel = std::sync::atomic::AtomicBool::new(true);
    let output = tool(&loaded, "mcp__fake__die").call_streaming(
        &ToolContext {
            workspace: &workspace,
            config: &config,
            mutation_authorizer: None,
            confirm: None,
        },
        &json!({}),
        &|_| {},
        &cancel,
    );
    assert!(output.is_error);
    assert_eq!(
        output.execution.effects,
        crate::runtime::execution::Effects::None
    );
    assert_eq!(
        call(&loaded, "mcp__fake__pid", json!({})).text,
        pid,
        "the same server remains alive because the die tool was never sent"
    );
}

#[test]
fn broken_servers_only_produce_notices_and_good_ones_still_load() {
    let missing = McpServerConfig {
        program: "/nonexistent/dial-mcp-server".into(),
        args: vec![],
        env: BTreeMap::new(),
        timeout_secs: 5,
        lifecycle_hooks: vec![],
        ..McpServerConfig::default()
    };
    let config = config_with(vec![
        ("good", fake_config("", 30)),
        ("missing", missing),
        ("badversion", fake_config("bad-protocol", 30)),
        ("silent", fake_config("silent", 30)),
        ("empty", fake_config("no-tools", 30)),
        ("badlist", fake_config("bad-list", 30)),
    ]);
    let started = Instant::now();
    // These are real child processes sharing a busy CI runner. Allow their startup and
    // handshake to complete; the silent server still exercises the bounded deadline.
    let loaded = load_with(&config, Duration::from_secs(5));
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "servers connect concurrently with a bounded budget"
    );

    assert!(
        tools_of(&loaded)
            .iter()
            .all(|t| t.name().starts_with("mcp__good__"))
    );
    assert_eq!(tools_of(&loaded).len(), 12, "{:?}", loaded.notices);
    let notice = |server: &str| {
        let prefix = format!("mcp `{server}`: ");
        let found: Vec<_> = loaded
            .notices
            .iter()
            .filter(|n| n.starts_with(&prefix))
            .collect();
        assert_eq!(found.len(), 1, "{server}: {:?}", loaded.notices);
        found[0].clone()
    };
    assert!(notice("missing").contains("starting `/nonexistent/dial-mcp-server`"));
    assert!(notice("badversion").contains("unsupported protocol version \"1999-01-01\""));
    assert!(notice("silent").contains("did not answer `initialize`"));
    assert!(notice("empty").contains("offers no tools"));
    assert!(notice("badlist").contains("list exploded"));
    assert_eq!(loaded.notices.len(), 5, "{:?}", loaded.notices);
}

#[test]
fn tools_from_servers_with_alike_names_never_collide() {
    let loaded = load(&config_with(vec![
        ("a.b", fake_config("", 30)),
        ("a_b", fake_config("", 30)),
    ]));
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    let names: BTreeSet<_> = tools_of(&loaded)
        .iter()
        .map(|t| t.name().to_owned())
        .collect();
    assert_eq!(names.len(), 24, "no name was shadowed");
    assert!(names.iter().all(|n| n.len() <= 64));
}

#[test]
fn nothing_is_started_without_configured_servers() {
    let loaded = load(&Config::default());
    assert!(tools_of(&loaded).is_empty() && loaded.notices.is_empty());
}

#[test]
fn inventory_reports_runtime_status_without_exposing_configuration_secrets() {
    let mut disabled = fake_config("", 30);
    disabled.enabled = false;
    disabled
        .env
        .insert("PRIVATE_TEST_VALUE".into(), "not-for-model-output".into());
    let config = config_with(vec![
        ("live", fake_config("", 30)),
        ("empty", fake_config("no-tools", 30)),
        ("failed", fake_config("bad-protocol", 30)),
        ("disabled", disabled),
    ]);
    let loaded = load(&config);
    let inventory = loaded.inventory_tool(&config);
    assert!(!inventory.needs_approval(&json!({})));
    // Install mutates the global config, so the inventory is never read-only. Only list and
    // search are reads; every action is scheduled exclusively because the hint is false.
    assert!(!inventory.read_only_hint());
    for action in ["list", "search"] {
        let args = json!({"action": action});
        assert!(!inventory.needs_approval(&args), "{action} only reads");
        assert_eq!(
            inventory.concurrency(&args),
            crate::tools::integrations::ext::Concurrency::Exclusive
        );
    }
    let install = json!({"action": "install", "id": "example"});
    assert!(inventory.needs_approval(&install));
    assert_eq!(
        inventory.concurrency(&install),
        crate::tools::integrations::ext::Concurrency::Exclusive
    );
    let (_dir, workspace) = testkit::workspace();
    let ctx = ToolContext {
        workspace: &workspace,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let output = inventory.call(&ctx, &json!({}));
    assert!(!output.is_error);
    assert!(!output.text.contains("not-for-model-output"));
    assert!(!output.text.contains("PRIVATE_TEST_VALUE"));
    let listing: Value = serde_json::from_str(&output.text).unwrap();
    let server = |name: &str| {
        listing["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|server| server["name"] == name)
            .unwrap()
    };
    assert_eq!(server("disabled")["status"], "disabled");
    assert_eq!(server("failed")["status"], "failed");
    assert_eq!(server("empty")["status"], "connected");
    assert_eq!(server("empty")["tools"], json!([]));
    assert_eq!(server("live")["status"], "connected");
    assert_eq!(server("live")["capabilities"], json!(["tools"]));
    assert!(
        server("live")["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "mcp__live__echo")
    );
    // Inventory observes, but must not start or reconnect a server as a side effect.
    let session = loaded
        .sessions
        .iter()
        .find(|session| session.name() == "live")
        .unwrap();
    let _turn = session.turn.lock(); // Keep automatic recovery from racing this observation.
    let _ = session.current().unwrap().request_with(
        "tools/call",
        json!({"name":"die","arguments":{}}),
        Duration::from_secs(5),
        &|| false,
        None,
    );
    let listing: Value = serde_json::from_str(&inventory.call(&ctx, &json!({})).text).unwrap();
    assert_eq!(
        listing["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|server| server["name"] == "live")
            .unwrap()["status"],
        "disconnected"
    );
}

#[test]
fn rebuilt_registry_discovers_and_calls_installed_mcp_tools() {
    use crate::tools::integrations::ext::Registry;
    let before = Registry::standard(&Config::default(), Vec::new());
    assert!(before.contains("mcp_servers"));
    assert!(!before.contains("mcp__installed__echo"));
    let state = tempfile::tempdir().unwrap();
    let mut config = config_with(vec![("installed", fake_config("", 30))]);
    config.user_dir = state.path().to_path_buf();
    let registry = Registry::standard(&config, Vec::new());
    let (_dir, workspace) = testkit::workspace();
    let ctx = ToolContext {
        workspace: &workspace,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let listing = registry.get("mcp_servers").unwrap().call(&ctx, &json!({}));
    let listing: Value = serde_json::from_str(&listing.text).unwrap();
    assert_eq!(listing["servers"][0]["status"], "connected");
    let name = listing["servers"][0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "mcp__installed__echo")
        .unwrap()["name"]
        .as_str()
        .unwrap();
    let tool = registry.get(name).unwrap();
    assert!(
        tool.needs_approval(&json!({})),
        "inventory does not grant approval"
    );
    assert_eq!(
        tool.call(&ctx, &json!({"text":"installed"})).text,
        "echo: installed"
    );
    let mut disabled = config.clone();
    disabled.mcp.get_mut("installed").unwrap().enabled = false;
    let reloaded = Registry::standard(&disabled, Vec::new());
    assert!(!reloaded.contains(name));
    let listing = reloaded.get("mcp_servers").unwrap().call(&ctx, &json!({}));
    let listing: Value = serde_json::from_str(&listing.text).unwrap();
    assert_eq!(listing["servers"][0]["status"], "disabled");
}

#[test]
fn server_environment_drops_inherited_credentials_but_keeps_explicit_entries() {
    let inherited = || {
        [
            ("PATH", "/usr/bin"),
            ("OPENAI_API_KEY", "sk-inherited"),
            ("GITHUB_TOKEN", "ghp_inherited"),
            ("DATABASE_DSN", "database-private"),
            ("SLACK_WEBHOOK_URL", "webhook-private"),
            ("SERVICE_JWT", "jwt-private"),
            ("OP_SESSION_personal", "op-private"),
            ("STRIPE_SK_LIVE", "stripe-private"),
            ("ARBITRARY_NAME", "unknown-private"),
            ("HTTPS_PROXY", "https://user@proxy.invalid"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
    };
    let none = BTreeMap::new();
    assert_eq!(
        client::server_env(inherited(), &none),
        vec![("PATH".to_owned(), "/usr/bin".to_owned())]
    );

    let explicit = BTreeMap::from([("GITHUB_TOKEN".to_owned(), "ghp_configured".to_owned())]);
    let env: BTreeMap<_, _> = client::server_env(inherited(), &explicit)
        .into_iter()
        .collect();
    assert_eq!(env["GITHUB_TOKEN"], "ghp_configured");
    assert_eq!(env["PATH"], "/usr/bin");
    assert!(!env.contains_key("OPENAI_API_KEY"));
}

/// A minimal streamable-HTTP MCP server: JSON for `initialize`, SSE for `tools/list`, 202 for notifications.
fn http_server(token: &'static str) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    http_server_with(token, "")
}

/// [`http_server`] whose 401 replies carry `challenge` as `WWW-Authenticate` (none when empty).
pub(super) fn http_server_with(
    token: &'static str,
    challenge: &'static str,
) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    http_server_fixture(token, challenge, false)
}

fn http_server_fixture(
    token: &'static str,
    challenge: &'static str,
    expire_first_call: bool,
) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/mcp",
        listener.local_addr().unwrap().port()
    );
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut generation = 0;
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut stream = stream;
            let (mut length, mut auth, mut session) = (0usize, String::new(), String::new());
            let mut request = String::new();
            if reader.read_line(&mut request).unwrap_or(0) == 0 {
                continue;
            }
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if lower.starts_with("authorization:") {
                    auth = line.split_once(':').unwrap().1.trim().to_owned();
                }
                if lower.starts_with("mcp-session-id:") {
                    session = line.split_once(':').unwrap().1.trim().to_owned();
                }
            }
            if request.starts_with("GET ") || request.starts_with("DELETE ") {
                let _ = stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            assert!(request.starts_with("POST "), "{request}");
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let message: Value = serde_json::from_slice(&body).unwrap();
            let method = message["method"].as_str().unwrap_or("").to_owned();
            log.lock()
                .unwrap()
                .push(format!("{method}|{auth}|{session}"));
            let mut respond = |status: &str, ctype: &str, extra: &str, body: String| {
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            };
            if auth != format!("Bearer {token}") {
                let extra = if challenge.is_empty() {
                    String::new()
                } else {
                    format!("WWW-Authenticate: {challenge}\r\n")
                };
                respond("401 Unauthorized", "text/plain", &extra, "no".into());
                continue;
            }
            let id = message["id"].clone();
            match method.as_str() {
                "initialize" => {
                    generation += 1;
                    respond("200 OK", "application/json", &format!("Mcp-Session-Id: sess-{generation}\r\n"),
                        json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"h","version":"1"}}}).to_string());
                }
                "tools/list" => respond("200 OK", "text/event-stream", "", format!("event: message\ndata: {}\n\n",
                    json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"hello","description":"d","inputSchema":{"type":"object"}}]}}))),
                "tools/call" if expire_first_call && session == "sess-1" =>
                    respond("404 Not Found", "text/plain", "", String::new()),
                "tools/call" => respond("200 OK", "application/json", "",
                    json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"hi over http"}]}}).to_string()),
                _ => respond("202 Accepted", "text/plain", "", String::new()),
            }
        }
    });
    (url, seen)
}

#[test]
fn temporary_http_connection_uses_oauth_grant_from_custom_user_directory() {
    let user = tempfile::tempdir().unwrap();
    let (url, seen) = http_server("custom-user-grant");
    // Seed a synthetic stored grant, not a bearer-env override: the HTTP transport must
    // find it through the caller's custom user_dir and server identity.
    crate::config::settings_store::write_private(
        &user.path().join("mcp-oauth-temporary.json"),
        serde_json::to_vec(&json!({
            "access": "custom-user-grant",
            "expires_at_ms": u64::MAX,
            "resource": url,
        }))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    let config = Config {
        user_dir: user.path().to_path_buf(),
        ..Default::default()
    };
    let server = McpServerConfig {
        url: Some(url),
        program: Default::default(),
        ..Default::default()
    };
    let specs = BTreeMap::from([("temporary".into(), server)]);
    let loaded = connect_extra(&specs, &config);
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    assert_eq!(loaded.sessions.len(), 1);
    let output = call(&loaded, "mcp__temporary__hello", json!({}));
    assert!(!output.is_error, "{}", output.text);
    let log = seen.lock().unwrap();
    assert!(log.iter().any(|line| line.starts_with("tools/call|")));
    assert!(
        log.iter()
            .all(|line| line.contains("|Bearer custom-user-grant|"))
    );
}

#[test]
fn health_check_tells_an_oauth_challenge_apart_from_a_broken_server() {
    let user = tempfile::tempdir().unwrap();
    let config = Config {
        user_dir: user.path().to_path_buf(),
        ..Default::default()
    };
    let remote = |url: String| McpServerConfig {
        url: Some(url),
        program: Default::default(),
        ..Default::default()
    };
    let (url, _) = http_server_with(
        "granted",
        "Bearer resource_metadata=\"http://127.0.0.1/.well-known/oauth-protected-resource/mcp\"",
    );
    let server = remote(url);
    let failure = catalog::check(&config, "remote", &server).unwrap_err();
    assert!(
        matches!(&failure, catalog::CheckFailure::SignIn(why) if why.contains("/mcp login remote")),
        "{failure:?}"
    );
    // A completed `/mcp login` stores a grant; the same entry then connects and lists its tools.
    crate::config::settings_store::write_private(
        &user.path().join("mcp-oauth-remote.json"),
        serde_json::to_vec(&json!({
            "access": "granted",
            "expires_at_ms": u64::MAX,
            "resource": server.url.as_deref().unwrap(),
        }))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    assert_eq!(catalog::check(&config, "remote", &server).unwrap(), 1);

    // A 401 without an OAuth challenge, or a server that cannot start, is a plain failure.
    let (plain, _) = http_server("granted");
    assert!(matches!(
        catalog::check(&config, "plain", &remote(plain)),
        Err(catalog::CheckFailure::Failed(_))
    ));
    let missing = McpServerConfig {
        program: "/nonexistent/dial-mcp-server".into(),
        ..Default::default()
    };
    assert!(matches!(
        catalog::check(&config, "missing", &missing),
        Err(catalog::CheckFailure::Failed(_))
    ));
}

#[test]
fn http_servers_handshake_with_a_bearer_token_session_and_sse_replies() {
    if !crate::tools::testkit::in_env_subprocess(
        "tools::integrations::mcp::tests::http_servers_handshake_with_a_bearer_token_session_and_sse_replies",
        &[("DIAL_TEST_MCP_TOKEN", "s3cret")],
    ) {
        return;
    }
    let (url, seen) = http_server("s3cret");
    let server = McpServerConfig {
        url: Some(url.clone()),
        bearer_env: Some("DIAL_TEST_MCP_TOKEN".into()),
        program: Default::default(),
        args: vec![],
        ..McpServerConfig::default()
    };
    let loaded = load(&config_with(vec![("web", server)]));
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    let out = call(&loaded, "mcp__web__hello", json!({}));
    assert!(
        !out.is_error && out.text.contains("hi over http"),
        "{}",
        out.text
    );
    let log = seen.lock().unwrap().clone();
    assert!(log.iter().all(|l| l.contains("|Bearer s3cret|")), "{log:?}");
    assert!(
        log.iter()
            .any(|l| l.starts_with("tools/call|") && l.ends_with("|sess-1")),
        "session id is echoed: {log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l.starts_with("notifications/initialized")),
        "{log:?}"
    );
}

#[test]
fn http_expired_session_fails_the_original_call_and_reconnects_for_the_next() {
    let (url, seen) = http_server_fixture("fixture", "", true);
    let server = McpServerConfig {
        url: Some(url),
        headers: [("Authorization".into(), "Bearer fixture".into())].into(),
        ..Default::default()
    };
    let loaded = load(&config_with(vec![("web", server)]));
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    let expired = call(&loaded, "mcp__web__hello", json!({}));
    assert!(
        expired.is_error && expired.text.contains("HTTP 404"),
        "{}",
        expired.text
    );
    let recovered = call(&loaded, "mcp__web__hello", json!({}));
    assert!(
        !recovered.is_error && recovered.text.contains("hi over http"),
        "{}",
        recovered.text
    );

    let log = seen.lock().unwrap();
    let relevant: Vec<_> = log
        .iter()
        .map(String::as_str)
        .filter(|row| {
            row.starts_with("initialize|")
                || row.starts_with("tools/list|")
                || row.starts_with("tools/call|")
        })
        .collect();
    assert_eq!(
        relevant,
        [
            "initialize|Bearer fixture|",
            "tools/list|Bearer fixture|sess-1",
            "tools/call|Bearer fixture|sess-1",
            "initialize|Bearer fixture|",
            "tools/list|Bearer fixture|sess-2",
            "tools/call|Bearer fixture|sess-2",
        ],
        "never replay the failed call; reauthenticate and refresh before dispatching again"
    );
}

#[test]
fn http_credential_failures_are_clear_and_config_needs_exactly_one_transport() {
    if !crate::tools::testkit::in_env_subprocess(
        "tools::integrations::mcp::tests::http_credential_failures_are_clear_and_config_needs_exactly_one_transport",
        &[("DIAL_TEST_MCP_WRONG", "wrong")],
    ) {
        return;
    }
    let (url, _) = http_server("right");
    let server = McpServerConfig {
        url: Some(url),
        bearer_env: Some("DIAL_TEST_MCP_WRONG".into()),
        program: Default::default(),
        args: vec![],
        ..McpServerConfig::default()
    };
    let loaded = load(&config_with(vec![("web", server.clone())]));
    assert!(
        tools_of(&loaded).is_empty() && loaded.notices[0].contains("refused the credentials"),
        "{:?}",
        loaded.notices
    );
    assert!(
        config_with(vec![("web", server.clone())])
            .validate()
            .is_ok()
    );
    let both = McpServerConfig {
        program: "x".into(),
        ..server.clone()
    };
    assert!(config_with(vec![("both", both)]).validate().is_err());
    let neither = McpServerConfig {
        url: None,
        ..server.clone()
    };
    assert!(config_with(vec![("neither", neither)]).validate().is_err());
    let insecure = McpServerConfig {
        url: Some("http://example.com/mcp".into()),
        ..server
    };
    assert!(
        config_with(vec![("insecure", insecure)])
            .validate()
            .is_err()
    );
}

/// A streamable-HTTP server whose `tools/call` stream sends a `ping` request and holds the final
/// reply until that ping is answered on a separate POST (or gives up after a few seconds).
fn ping_first_server() -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::mpsc;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/mcp",
        listener.local_addr().unwrap().port()
    );
    let (answered, answer) = mpsc::channel::<()>();
    let answer = Arc::new(std::sync::Mutex::new(answer));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (answered, answer) = (answered.clone(), answer.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut stream = stream;
                let (mut length, mut get) = (0usize, false);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    get |= line.starts_with("GET ");
                    if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                }
                let head = |status: &str, ctype: &str, extra: &str| {
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\n{extra}Connection: close\r\n"
                    )
                };
                if get {
                    let _ = stream.write_all(
                        format!(
                            "{}Content-Length: 0\r\n\r\n",
                            head("405 Method Not Allowed", "text/plain", "")
                        )
                        .as_bytes(),
                    );
                    return;
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let message: Value = serde_json::from_slice(&body).unwrap();
                let id = message["id"].clone();
                let fixed =
                    |stream: &mut std::net::TcpStream, ctype: &str, extra: &str, body: String| {
                        let _ = stream.write_all(
                            format!(
                                "{}Content-Length: {}\r\n\r\n{body}",
                                head("200 OK", ctype, extra),
                                body.len()
                            )
                            .as_bytes(),
                        );
                    };
                match message["method"].as_str() {
                    Some("initialize") => fixed(&mut stream, "application/json", "Mcp-Session-Id: s\r\n",
                        json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"p","version":"1"}}}).to_string()),
                    Some("tools/list") => fixed(&mut stream, "application/json", "",
                        json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"hello","description":"d","inputSchema":{"type":"object"}}]}}).to_string()),
                    Some("tools/call") => {
                        let _ = stream.write_all(format!("{}\r\n", head("200 OK", "text/event-stream", "")).as_bytes());
                        let ping = json!({"jsonrpc":"2.0","id":"srv-1","method":"ping"});
                        let _ = stream.write_all(format!("event: message\ndata: {ping}\n\n").as_bytes());
                        let _ = stream.flush();
                        let got = answer.lock().unwrap().recv_timeout(Duration::from_secs(3));
                        if got.is_ok() {
                            let done = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"after ping"}]}});
                            let _ = stream.write_all(format!("event: message\ndata: {done}\n\n").as_bytes());
                        }
                    }
                    _ => {
                        if message["id"] == "srv-1" && message.get("result").is_some() {
                            let _ = answered.send(());
                        }
                        let _ = stream.write_all(format!("{}Content-Length: 0\r\n\r\n", head("202 Accepted", "text/plain", "")).as_bytes());
                    }
                }
            });
        }
    });
    url
}

#[test]
fn server_requests_on_an_open_call_stream_are_answered_before_it_closes() {
    let server = McpServerConfig {
        url: Some(ping_first_server()),
        program: Default::default(),
        args: vec![],
        timeout_secs: 20,
        ..McpServerConfig::default()
    };
    let loaded = load(&config_with(vec![("ping", server)]));
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    let out = call(&loaded, "mcp__ping__hello", json!({}));
    assert!(
        !out.is_error && out.text.contains("after ping"),
        "{}",
        out.text
    );
}

#[test]
fn listing_fetched_before_an_invalidation_is_not_cached() {
    let mut listing = Listing::default();
    let before = listing.generation;
    listing.reset();
    listing.store(before, |cache| {
        cache.resources = Some(json!({"stale": true}))
    });
    assert!(
        listing.resources.is_none(),
        "reconnect must beat an in-flight list"
    );

    let loaded = load_fake();
    let session = &loaded.sessions[0];
    let before = session.listing.lock().generation;
    session.on_signal(Signal::PromptsChanged);
    let after = session.listing.lock().generation;
    assert_ne!(before, after);
    session
        .listing
        .lock()
        .store(before, |cache| cache.prompts = Some(json!({"stale": true})));
    assert!(session.listing.lock().prompts.is_none());
    session
        .listing
        .lock()
        .store(after, |cache| cache.prompts = Some(json!({"fresh": true})));
    assert!(session.listing.lock().prompts.is_some());
}

/// A server that answers `initialize` only once the returned path exists.
fn gated(dir: &tempfile::TempDir) -> (Config, std::path::PathBuf) {
    let open = dir.path().join("open");
    let mut server = fake_config("gate", 30);
    server
        .env
        .insert(fake::GATE_ENV.to_owned(), open.display().to_string());
    let mut config = config_with(vec![("gated", server)]);
    config.user_dir = dir.path().join("state");
    (config, open)
}

fn until_finished(connecting: &Connecting) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !connecting.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the gated server never connected"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_registry_does_not_wait_for_servers_still_connecting_and_adopts_them_once_ready() {
    use crate::tools::integrations::ext::Registry;
    let dir = tempfile::tempdir().unwrap();
    let (config, open) = gated(&dir);
    let connecting = Connecting::spawn(&config).unwrap();
    let mut registry = Registry::new();
    registry.attach_mcp(&config, Startup::Connecting(connecting.clone()));

    assert!(!connecting.is_finished(), "the gate holds `initialize`");
    assert!(registry.contains("mcp_servers"));
    assert!(!registry.contains("mcp__gated__echo"));
    assert_eq!(registry.mcp_connecting(), Some(vec!["gated".to_owned()]));
    assert!(
        !registry.adopt_mcp(false),
        "nothing is adopted before it connects"
    );
    assert!(!registry.sync_mcp());

    std::fs::write(&open, "").unwrap();
    until_finished(&connecting);
    assert!(registry.adopt_mcp(false));
    assert!(registry.contains("mcp__gated__echo"));
    assert_eq!(registry.mcp_connecting(), None);
    assert!(
        registry.sync_mcp(),
        "adoption is reported once, so offered schemas and the prompt are rebuilt"
    );
    assert!(!registry.sync_mcp());
}

#[test]
fn ready_servers_publish_before_a_stall_without_reassigning_tool_names() {
    use crate::tools::integrations::ext::Registry;
    let dir = tempfile::tempdir().unwrap();
    let (mut config, open) = gated(&dir);
    let gate = config.mcp.remove("gated").unwrap();
    config.mcp.insert("a b".into(), gate);
    config.mcp.insert("a.b".into(), fake_config("", 30));
    config.mcp.insert("z".into(), fake_config("many-tools", 30));
    let connecting = Connecting::spawn(&config).unwrap();
    let mut registry = Registry::new();
    registry.attach_mcp(&config, Startup::Connecting(connecting.clone()));
    let deadline = Instant::now() + Duration::from_secs(10);
    let fast_tool = "mcp__z__tool-0";
    while !registry.contains(fast_tool) {
        assert!(
            Instant::now() < deadline,
            "the independent server waited for the gate"
        );
        registry.adopt_mcp(false);
        thread::sleep(Duration::from_millis(10));
    }
    let fast = registry.get(fast_tool).unwrap().clone();
    assert_eq!(registry.take_notices().len(), 1, "bounded catalog notice");
    assert!(!registry.contains("mcp__a_b__echo"));
    assert_eq!(
        registry.mcp_connecting(),
        Some(vec!["a b".into(), "a.b".into()])
    );
    std::fs::write(open, "").unwrap();
    until_finished(&connecting);
    let Startup::Ready(rebuilt) = registry.mcp_handoff().unwrap().startup() else {
        panic!("a handoff that finished between turns should be ready");
    };
    assert!(
        rebuilt.notices.is_empty(),
        "handoff repeated the fast server's startup notice"
    );
    assert!(
        !registry.contains("mcp__a_b__echo"),
        "background completion is not publication"
    );
    assert!(registry.adopt_mcp(false));
    assert!(Arc::ptr_eq(&fast, registry.get(fast_tool).unwrap()));
    assert_eq!(
        registry.get("mcp__a_b__echo").unwrap().lifecycle_channel(),
        Some("a b")
    );
    for tool in tools_of(connecting.wait()) {
        assert_eq!(
            registry.get(tool.name()).unwrap().lifecycle_channel(),
            tool.lifecycle_channel(),
            "{}",
            tool.name()
        );
    }
    assert!(registry.mcp_connecting().is_none());
}

#[test]
fn an_explicit_need_waits_for_servers_still_connecting() {
    use crate::tools::integrations::ext::Registry;
    let dir = tempfile::tempdir().unwrap();
    let (config, open) = gated(&dir);
    let connecting = Connecting::spawn(&config).unwrap();
    let mut registry = Registry::new();
    registry.attach_mcp(&config, Startup::Connecting(connecting));
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(open, "").unwrap();
    });

    // Listing servers reports their real state, not "failed" for one still connecting.
    let (_dir, workspace) = testkit::workspace();
    let ctx = ToolContext {
        workspace: &workspace,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let listing = registry.get("mcp_servers").unwrap().call(&ctx, &json!({}));
    let listing: Value = serde_json::from_str(&listing.text).unwrap();
    assert_eq!(listing["servers"][0]["status"], "connected");

    assert!(registry.adopt_mcp(true));
    release.join().unwrap();
    assert!(registry.contains("mcp__gated__echo"));
    assert!(registry.contains("mcp_servers"));
}

#[test]
fn a_rebuilt_registry_adopts_handed_over_servers_without_reconnecting() {
    use crate::tools::integrations::ext::Registry;
    let config = config_with(vec![("fake", fake_config("", 30))]);
    let loaded = load_with(&config, CONNECT_TIMEOUT);
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    let session = loaded.sessions[0].clone();
    let mut old = Registry::new();
    old.attach_mcp(&config, Startup::Ready(loaded));
    assert!(old.contains("mcp__fake__echo"));

    let slot = std::sync::Mutex::new(None);
    retain_in(
        &slot,
        old.mcp_handoff()
            .expect("connected servers are handed over"),
    );
    drop(old);
    // A settings change that leaves MCP alone keeps the handed-over servers: nothing reconnects.
    prefetch_in(&slot, &config);
    assert!(!pending_in(&slot), "no reconnect is pending");
    let adopted = take_from(&slot, &config).expect("kept for the same servers");
    let loaded = adopted.wait().clone();
    assert!(
        Arc::ptr_eq(&loaded.sessions[0], &session),
        "the rebuilt agent adopts the same server session"
    );
    assert!(
        loaded.notices.is_empty(),
        "startup notices are not repeated"
    );
    let mut rebuilt = Registry::new();
    rebuilt.attach_mcp(&config, Startup::Ready(loaded));
    assert!(rebuilt.contains("mcp__fake__echo"));
}

#[test]
fn a_changed_mcp_configuration_stops_handed_over_servers() {
    let config = config_with(vec![("fake", fake_config("", 30))]);
    let loaded = load_with(&config, CONNECT_TIMEOUT);
    assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
    let session = Arc::downgrade(&loaded.sessions[0]);
    let slot = std::sync::Mutex::new(None);
    retain_in(&slot, Connecting::ready(&config, loaded));

    let without = Config {
        mcp: BTreeMap::new(),
        ..config.clone()
    };
    prefetch_in(&slot, &without);
    assert!(slot.lock().unwrap().is_none());
    assert!(session.upgrade().is_none(), "the old servers are stopped");
}

#[test]
fn dropping_a_pass_still_connecting_cancels_it_without_waiting_for_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    let (config, _never_opened) = gated(&dir);
    let connecting = Connecting::spawn(&config).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    drop(connecting);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "exit waited {:?} for a server's 30 s startup budget",
        started.elapsed()
    );
}

/// A streamable-HTTP server that takes `delay` to answer the `DELETE` ending a session and counts
/// the deletions it answered.
fn slow_teardown_server(delay: Duration) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/mcp",
        listener.local_addr().unwrap().port()
    );
    let deleted = Arc::new(AtomicUsize::new(0));
    let count = deleted.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let count = count.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut stream = stream;
                let (mut method, mut length) = (String::new(), 0usize);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if method.is_empty() {
                        method = line.split(' ').next().unwrap_or_default().to_owned();
                    }
                    if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                }
                let respond = |stream: &mut std::net::TcpStream,
                               status: &str,
                               extra: &str,
                               body: String| {
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                };
                match method.as_str() {
                    "GET" => respond(&mut stream, "405 Method Not Allowed", "", String::new()),
                    "DELETE" => {
                        std::thread::sleep(delay);
                        count.fetch_add(1, Ordering::SeqCst);
                        respond(&mut stream, "200 OK", "", String::new());
                    }
                    _ => {
                        let mut body = vec![0; length];
                        reader.read_exact(&mut body).unwrap();
                        let message: Value = serde_json::from_slice(&body).unwrap();
                        let id = message["id"].clone();
                        match message["method"].as_str().unwrap_or_default() {
                            "initialize" => respond(&mut stream, "200 OK", "Mcp-Session-Id: sess-slow\r\n",
                                json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"slow","version":"1"}}}).to_string()),
                            "tools/list" => respond(&mut stream, "200 OK", "",
                                json!({"jsonrpc":"2.0","id":id,"result":{"tools":[]}}).to_string()),
                            _ => respond(&mut stream, "202 Accepted", "", String::new()),
                        }
                    }
                }
            });
        }
    });
    (url, deleted)
}

#[test]
fn dropping_a_load_ends_every_server_session_at_once() {
    use std::sync::atomic::Ordering;
    let delay = Duration::from_secs(1);
    let servers: Vec<_> = (0..3).map(|_| slow_teardown_server(delay)).collect();
    let config = config_with(
        servers
            .iter()
            .enumerate()
            .map(|(index, (url, _))| {
                (
                    ["one", "two", "three"][index],
                    McpServerConfig {
                        url: Some(url.clone()),
                        program: Default::default(),
                        ..McpServerConfig::default()
                    },
                )
            })
            .collect(),
    );
    let connecting = Connecting::spawn(&config).unwrap();
    until_finished(&connecting);

    let started = Instant::now();
    drop(connecting);
    let elapsed = started.elapsed();
    for (_, deleted) in &servers {
        assert_eq!(deleted.load(Ordering::SeqCst), 1, "every session is ended");
    }
    // One after another the three deletions take at least 3 s; together about one delay.
    assert!(
        elapsed < delay * 5 / 2,
        "ending three sessions took {elapsed:?}, one after another"
    );
}

mod health_tests;
