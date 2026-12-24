use super::*;

fn chat() -> Chat {
    let tool = |name: &str| {
        json!({"type":"function","function":{"name":name,"parameters":{
            "type":"object",
            "properties":{"path":{"type":"string","pattern":"^/"},"n":{"type":"integer","minimum":1}}
        }}})
    };
    Chat {
        tools: vec![tool("read"), tool("odd")],
        ..request()
    }
}

fn refusal(message: &str) -> Script {
    fake::json(400, &json!({"error":{"message":message}}))
}

fn remote(url: &str, user_dir: &Path) -> Backend {
    backend(endpoint(&format!("{url}/v1"))).with_steering(&crate::config::types::Config {
        user_dir: user_dir.to_path_buf(),
        ..Default::default()
    })
}

fn send(remote: &mut Backend, notices: &mut Vec<String>) -> Result<Reply> {
    remote.chat_with_control(
        None,
        &chat(),
        5,
        None,
        &mut |text| notices.push(text.to_owned()),
        Arc::new(AtomicBool::new(false)),
    )
}

#[test]
fn a_refused_schema_is_simplified_in_order_and_the_result_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let server = fake::serve(vec![
        refusal("Invalid schema for function 'read': 'pattern' is not permitted"),
        refusal("Invalid schema for function 'odd': unsupported"),
        refusal("Invalid schema for function 'odd': unsupported"),
        ok("one"),
        ok("two"),
    ]);
    let mut notices = Vec::new();
    let mut first = remote(&server.url, dir.path());
    assert_eq!(send(&mut first, &mut notices).unwrap().text, "one");
    assert_eq!(notices.len(), 3, "{notices:?}");
    assert!(notices[0].contains("without `pattern`"), "{notices:?}");
    assert!(notices[1].contains("basic types"), "{notices:?}");
    assert!(notices[2].contains("tool `odd`"), "{notices:?}");

    let report = first.tool_schema_report(None).unwrap();
    assert!(report.contains("left out tool `odd`"), "{report}");
    assert!(report.contains("read  "), "{report}");
    let read = first.tool_schema_report(Some("read")).unwrap();
    assert!(!read.contains("minimum"), "{read}");
    assert!(first.tool_schema_report(Some("odd")).is_err());

    // A new backend starts from the accepted form and says once what is missing.
    let mut notices = Vec::new();
    assert_eq!(
        send(&mut remote(&server.url, dir.path()), &mut notices)
            .unwrap()
            .text,
        "two"
    );
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("odd"), "{notices:?}");

    let bodies: Vec<_> = server
        .requests()
        .iter()
        .map(|raw| fake::body(raw))
        .collect();
    let properties =
        |body: &serde_json::Value| body["tools"][0]["function"]["parameters"]["properties"].clone();
    assert_eq!(properties(&bodies[0])["path"]["pattern"], "^/");
    assert_eq!(
        properties(&bodies[1]),
        json!({"path":{"type":"string"},"n":{"type":"integer","minimum":1}})
    );
    assert_eq!(
        properties(&bodies[2]),
        json!({"path":{"type":"string"},"n":{"type":"integer"}})
    );
    assert_eq!(bodies[2]["tools"].as_array().unwrap().len(), 2);
    assert_eq!(bodies[3]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(bodies[4]["tools"], bodies[3]["tools"]);
    // Only the hashed route, model name and the changes are stored.
    let saved =
        std::fs::read_to_string(crate::config::paths::tool_schema_fits_file(dir.path())).unwrap();
    assert!(
        !saved.contains("sk-secret") && !saved.contains("127.0.0.1"),
        "{saved}"
    );
}

#[test]
fn a_persistent_refusal_ends_with_the_providers_error_and_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let message = "tool schema is not acceptable";
    let server = fake::serve(vec![refusal(message), refusal(message)]);
    let error = send(&mut remote(&server.url, dir.path()), &mut Vec::new()).unwrap_err();
    assert!(format!("{error:#}").contains(message), "{error:#}");
    assert_eq!(server.requests().len(), 2, "authored, then basic");
    assert!(!crate::config::paths::tool_schema_fits_file(dir.path()).exists());
}

#[test]
fn other_bad_requests_do_not_change_the_schemas() {
    let dir = tempfile::tempdir().unwrap();
    let server = fake::serve(vec![refusal("Invalid schema for response_format 'answer'")]);
    let mut notices = Vec::new();
    assert!(send(&mut remote(&server.url, dir.path()), &mut notices).is_err());
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(server.requests().len(), 1);
}
