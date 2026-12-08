use super::super::{decode, encode, project, project_with};
use crate::{
    agent::safety::approval::is_read_only,
    config::types::Config,
    llm::ToolCall,
    tools::{self, integrations::ext::Registry},
};
use serde_json::{Value, json};

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "execution-route".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

#[test]
fn grouped_git_keeps_forge_option_and_approval_separate_from_native_git() {
    let mut config = Config {
        integrations: vec!["git".into(), "github".into()],
        ..Config::default()
    };
    config.image.auto = false;
    let registry = Registry::standard(&config, Vec::new());
    let mut tools = vec![registry.get("git").unwrap().schema()];
    project_with(&mut tools, |_| true, Some(&registry));
    for (public, owner, read_only) in [
        (
            json!({"action":"native","operation":"status"}),
            json!({"action":"status"}),
            true,
        ),
        (
            json!({"action":"native","operation":"commit","message":"test"}),
            json!({"action":"commit","message":"test"}),
            false,
        ),
        (
            json!({"action":"github","operation":"repo_view"}),
            json!({"forge":"github","op":"repo_view"}),
            true,
        ),
        (
            json!({"action":"github","operation":"pr_create"}),
            json!({"forge":"github","op":"pr_create"}),
            false,
        ),
    ] {
        let mut request = call("git", public.clone());
        decode(&mut request, &tools).unwrap();
        assert_eq!((request.name.as_str(), &request.arguments), ("git", &owner));
        assert_eq!(
            is_read_only(&registry, &request.name, &request.arguments),
            read_only
        );
        encode(&mut request);
        assert_eq!(request.arguments, public);
    }
    for invalid in [
        json!({"action":"github","operation":"repo_view","forge":"gitlab"}),
        json!({"action":"native","operation":"status","forge":"github"}),
        json!({"action":"gitlab","operation":"mr_list"}),
        json!({"action":"github","operation":"repo_view","cwd":"."}),
        json!({"action":"github","operation":"status"}),
        json!({"action":"native","operation":"repo_view"}),
    ] {
        assert!(
            decode(&mut call("git", invalid.clone()), &tools).is_err(),
            "{invalid}"
        );
    }

    for operation in ["diff", "log", "status"] {
        let mut request = call("git", json!({"action":operation}));
        let error = decode(&mut request, &tools).unwrap_err();
        assert!(error.contains(&format!(
            r#"{{"action":"native","operation":"{operation}"}}"#
        )));
    }
    let mut standalone = tools::vcs::gh::tools(&config);
    let mut schemas = vec![standalone.pop().unwrap().schema()];
    project(&mut schemas);
    let mut request = call("git", json!({"action":"github","operation":"repo_view"}));
    decode(&mut request, &schemas).unwrap();
    assert_eq!(request.name, "github");
    assert_eq!(request.arguments, json!({"op":"repo_view"}));
    assert!(
        decode(
            &mut call("git", json!({"action":"native","operation":"status"})),
            &schemas
        )
        .is_err()
    );
}

#[test]
fn jobs_routes_keep_nested_launches_under_bg_and_watches_under_monitor_policy() {
    let config = Config::default();
    let mut registry = Registry::new();
    for tool in tools::exec::background::tools(&config) {
        registry.register(tool);
    }
    let mut tools = vec![registry.get("bg").unwrap().schema()];
    project_with(&mut tools, |_| true, Some(&registry));

    let nested_call = json!({"name":"read","arguments":{"action":"file","path":"Cargo.toml"}});
    let mut launch = call(
        "jobs",
        json!({"action":"start","call":nested_call,"name":"probe"}),
    );
    decode(&mut launch, &tools).unwrap();
    assert_eq!(launch.name, "bg");
    let request = tools::exec::background::tool_call_request(&launch.arguments)
        .unwrap()
        .unwrap();
    assert_eq!(request.name.as_deref(), Some("probe"));
    assert_eq!(request.tool, "read");
    assert_eq!(
        request.arguments,
        json!({"action":"file","path":"Cargo.toml"})
    );
    assert!(!is_read_only(&registry, &launch.name, &launch.arguments));

    let public = json!({"action":"output","name":"probe","cursor":"start"});
    let mut output = call("jobs", public.clone());
    decode(&mut output, &tools).unwrap();
    assert_eq!(output.name, "bg");
    assert!(is_read_only(&registry, &output.name, &output.arguments));
    encode(&mut output);
    assert_eq!(output.arguments, public);

    let public = json!({"action":"wait","name":"probe","until_exit":true});
    let mut wait = call("jobs", public.clone());
    decode(&mut wait, &tools).unwrap();
    assert_eq!(wait.name, "bg");
    assert_eq!(wait.arguments["until_exit"], true);
    assert!(is_read_only(&registry, &wait.name, &wait.arguments));
    encode(&mut wait);
    assert_eq!(wait.arguments, public);

    for invalid in [
        json!({"action":"start","call":nested_call,"command":"echo test"}),
        json!({"action":"start","call":nested_call,"persist":true}),
        json!({"action":"wait","call":nested_call}),
        json!({"action":"watch","call":nested_call,"after_secs":1}),
        json!({"action":"start"}),
        json!({"action":"start","command":"echo test","after_secs":1}),
        json!({"action":"start","command":"echo test","cursor":"start"}),
        json!({"action":"wait","name":"probe","cursor":"start"}),
        json!({"action":"start","command":"echo test","until_exit":true}),
        json!({"action":"output","name":"probe","until_exit":true}),
        json!({"action":"watch","command":"echo test","after_secs":1}),
        json!({"action":"watch","duration_secs":0}),
        json!({"action":"restore"}),
    ] {
        assert!(
            decode(&mut call("jobs", invalid.clone()), &tools).is_err(),
            "{invalid} bypassed bg launch or watch constraints"
        );
    }
    for (public, read_only) in [
        (json!({"action":"watch","after_secs":1}), false),
        (json!({"action":"watches"}), true),
        (json!({"action":"restore","name":"existing"}), false),
    ] {
        let mut watch = call("jobs", public.clone());
        decode(&mut watch, &tools).unwrap();
        assert_eq!(watch.name, "bg");
        let (owner, _) = tools::surface::facade::owner_view(&watch.name, &watch.arguments);
        assert_eq!(owner, "monitor");
        assert_eq!(
            is_read_only(&registry, &watch.name, &watch.arguments),
            read_only
        );
        encode(&mut watch);
        assert_eq!(watch.arguments, public);
    }
}

#[test]
fn mcp_inventory_install_never_stands_in_for_scoped_server_tool() {
    let mut registry = Registry::new();
    let config = Config::default();
    registry.register(tools::integrations::mcp::McpLoad::default().inventory_tool(&config));
    let scoped = crate::runtime::schema::tool_schema(
        "mcp__demo__status",
        "Scoped test tool",
        json!({}),
        &[],
    );
    let mut schemas = vec![
        registry.get("mcp_servers").unwrap().schema(),
        scoped.clone(),
    ];
    project(&mut schemas);
    assert!(schemas.contains(&scoped));
    for (public, read_only) in [
        (json!({"action":"list"}), true),
        (json!({"action":"search","query":"documentation"}), true),
        (json!({"action":"install","id":"catalog-id"}), false),
    ] {
        let mut request = call("mcp", public);
        decode(&mut request, &schemas).unwrap();
        assert_eq!(request.name, "mcp_servers");
        assert_eq!(
            is_read_only(&registry, &request.name, &request.arguments),
            read_only
        );
    }
    assert!(decode(&mut call("mcp", json!({"action":"install"})), &schemas).is_err());
    assert!(
        decode(
            &mut call("mcp", json!({"action":"call","name":"mcp__demo__status"})),
            &schemas
        )
        .is_err()
    );

    let mut old_default = call("mcp_servers", json!({}));
    encode(&mut old_default);
    assert_eq!(
        (old_default.name.as_str(), old_default.arguments),
        ("mcp", json!({"action":"list"}))
    );
}

#[test]
fn tools_exact_selection_does_not_dispatch_as_query_or_bypass_atomic_swap() {
    crate::agent::run::tool_exposure::default_offer_tests::with_default_agent("", |agent| {
        let mut schemas = agent.schemas(&["tool_search".to_owned()]).unwrap();
        project(&mut schemas);
        for (public, expected_owner, expected_arguments) in [
            (
                json!({"action":"discover","query":"git.native","load":true}),
                "tool_search",
                json!({"query":"git.native","load":true}),
            ),
            (
                json!({"action":"load","names":["git.native"],"unload":["jobs.wait"]}),
                "tool_load",
                json!({"names":["git.native"],"unload":["jobs.wait"]}),
            ),
            (
                json!({"action":"unload","names":["git.native"]}),
                "tool_load",
                json!({"unload":["git.native"]}),
            ),
        ] {
            let mut request = call("tools", public.clone());
            decode(&mut request, &schemas).unwrap();
            let (owner, arguments) =
                tools::surface::facade::owner_view(&request.name, &request.arguments);
            assert_eq!(
                (owner.as_str(), arguments),
                (expected_owner, expected_arguments)
            );
            encode(&mut request);
            assert_eq!(
                (request.name.as_str(), request.arguments),
                ("tools", public)
            );
        }
        for invalid in [
            json!({"action":"discover","query":"git","names":["shell.run"]}),
            json!({"action":"load","query":"git"}),
            json!({"action":"unload","unload":["git.native"]}),
        ] {
            assert!(
                decode(&mut call("tools", invalid.clone()), &schemas).is_err(),
                "{invalid}"
            );
        }
    });
}

#[test]
fn notebook_offer_splits_read_from_revisioned_mutations() {
    let mut config = Config::default();
    config.integrations.push("notebook".into());
    let mut registry = Registry::new();
    for tool in tools::fs::notebook::tools(&config) {
        registry.register(tool);
    }
    let native = registry.get("notebook").unwrap().schema();
    let mut schemas = vec![native.clone()];
    project(&mut schemas);

    for (name, public, owner_action, read_only) in [
        (
            "read",
            json!({"action":"notebook","path":"note.ipynb","index":0,"offset":1}),
            "read",
            true,
        ),
        (
            "edit",
            json!({"action":"notebook","operation":"edit","path":"note.ipynb","index":0,"source":"new text","revision":"old"}),
            "edit",
            false,
        ),
        (
            "edit",
            json!({"action":"notebook","operation":"move","path":"note.ipynb","index":0,"to":1,"revision":"old"}),
            "move",
            false,
        ),
    ] {
        let mut request = call(name, public.clone());
        decode(&mut request, &schemas).unwrap();
        assert_eq!(request.name, "notebook");
        assert_eq!(request.arguments["action"], owner_action);
        assert!(request.arguments.get("operation").is_none());
        assert_eq!(
            is_read_only(&registry, &request.name, &request.arguments),
            read_only
        );
        encode(&mut request);
        assert_eq!((request.name.as_str(), request.arguments), (name, public));
    }

    for (name, arguments) in [
        (
            "read",
            json!({"action":"notebook","operation":"edit","path":"note.ipynb"}),
        ),
        (
            "read",
            json!({"action":"notebook","path":"note.ipynb","source":"unexpected"}),
        ),
        (
            "edit",
            json!({"action":"notebook","operation":"read","path":"note.ipynb","index":0,"revision":"old"}),
        ),
        (
            "edit",
            json!({"action":"notebook","operation":"edit","path":"note.ipynb","index":0,"source":"new text"}),
        ),
    ] {
        assert!(
            decode(&mut call(name, arguments.clone()), &schemas).is_err(),
            "{arguments}"
        );
    }

    let mut read_only = vec![native];
    project_with(
        &mut read_only,
        |route| route.public == "read",
        Some(&registry),
    );
    assert!(decode(&mut call("edit", json!({"action":"notebook","operation":"delete","path":"note.ipynb","index":0,"revision":"old"})), &read_only).is_err());
    assert!(
        decode(
            &mut call(
                "notebook",
                json!({"action":"delete","path":"note.ipynb","index":0,"revision":"old"})
            ),
            &read_only
        )
        .is_err()
    );
}

#[test]
fn specialist_routes_preserve_native_contracts_without_granting_permissions() {
    let config = Config::default();
    let mut registry = Registry::new();
    for tool in tools::knowledge::live_db::tools(&config)
        .into_iter()
        .chain(tools::code::ida::tools(&config))
        .chain([crate::security::tool::tool()])
    {
        registry.register(tool);
    }
    let mut schemas = ["db_query", "ida", "security_scan"]
        .map(|name| registry.get(name).unwrap().schema())
        .to_vec();
    project_with(&mut schemas, |_| true, Some(&registry));

    for (family, public, owner, native_action, read_only) in [
        (
            "read",
            json!({"action":"database","engine":"sqlite","path":"test.db","sql":"SELECT 1"}),
            "db_query",
            None,
            false,
        ),
        (
            "code_intel",
            json!({"action":"scan","operation":"scans"}),
            "security_scan",
            None,
            true,
        ),
        (
            "code_intel",
            json!({"action":"scan","operation":"disposition","scan":"secscan_fixture","finding":"secf_fixture","status":"fixed"}),
            "security_scan",
            None,
            false,
        ),
        (
            "debugger",
            json!({"action":"ida","operation":"list"}),
            "ida",
            Some("list"),
            true,
        ),
        (
            "debugger",
            json!({"action":"ida","operation":"open","db":"artifact.bin"}),
            "ida",
            Some("open"),
            false,
        ),
    ] {
        let mut request = call(family, public.clone());
        decode(&mut request, &schemas).unwrap();
        assert_eq!(request.name, owner);
        assert_eq!(request.arguments["action"].as_str(), native_action);
        if owner == "security_scan" {
            assert_eq!(request.arguments["operation"], public["operation"]);
        }
        assert_eq!(
            is_read_only(&registry, &request.name, &request.arguments),
            read_only
        );
        encode(&mut request);
        assert_eq!((request.name.as_str(), request.arguments), (family, public));
    }
    for (family, arguments) in [
        (
            "read",
            json!({"action":"database","engine":"sqlite","path":"test.db"}),
        ),
        ("code_intel", json!({"action":"scan","operation":"hover"})),
        (
            "debugger",
            json!({"action":"ida","operation":"attach","adapter":"gdb"}),
        ),
    ] {
        assert!(
            decode(&mut call(family, arguments.clone()), &schemas).is_err(),
            "{arguments}"
        );
    }

    let mut schemas = tools::schemas(&["read"], crate::config::types::EditMode::default()).unwrap();
    project(&mut schemas);
    assert!(
        decode(
            &mut call(
                "read",
                json!({"action":"database","engine":"sqlite","path":"test.db","sql":"SELECT 1"})
            ),
            &schemas
        )
        .is_err()
    );
}
