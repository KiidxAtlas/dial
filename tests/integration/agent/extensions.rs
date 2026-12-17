//! Extension execution and atomic registration.
use super::*;

#[test]
fn dynamic_extension_sdk_executes_with_approval_and_evidence() {
    use dial::tools::ext::{Tool, ToolContext};
    struct Inspect;
    impl Tool for Inspect {
        fn name(&self) -> &str {
            "sdk_inspect"
        }
        fn schema(&self) -> Value {
            json!({"type":"function","function":{"name":"sdk_inspect","description":"Read the SDK consumer fixture","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}})
        }
        fn needs_approval(&self, _: &Value) -> bool {
            true
        }
        fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
            let result = ctx
                .workspace
                .resolve(args["path"].as_str().unwrap())
                .and_then(|path| std::fs::read_to_string(path).map_err(|e| e.to_string()));
            match result {
                Ok(text) => ToolOutput {
                    execution: Default::default(),
                    data: None,
                    text,
                    is_error: false,
                },
                Err(text) => ToolOutput {
                    execution: Default::default(),
                    data: None,
                    text,
                    is_error: true,
                },
            }
        }
    }
    struct Consumer;
    impl dial::extensions::Extension for Consumer {
        fn name(&self) -> &str {
            "consumer"
        }
        fn tools(&self) -> Vec<Arc<dyn Tool>> {
            vec![Arc::new(Inspect)]
        }
    }
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"discover","query":"sdk_inspect"})),
        Reply::Call("tools", json!({"action":"load","names":["sdk_inspect"]})),
        Reply::Call("sdk_inspect", json!({"path":"fixture.txt"})),
        Reply::Text("SDK result received"),
    ]);
    let mut e = env(&server.url, "ask");
    e.config.assistance.compact_tools = true;
    std::fs::write(
        e.project.path().join("fixture.txt"),
        "real consumer evidence",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut host = dial::extensions::ExtensionHost::default();
    host.install(&mut a, &Consumer).unwrap();
    assert!(host.install(&mut a, &Consumer).is_err());
    assert!(a.register_tool(Arc::new(Inspect)).is_err());
    struct Unsupported;
    impl dial::extensions::Extension for Unsupported {
        fn name(&self) -> &str {
            "unsupported"
        }
        fn api_version(&self) -> u32 {
            dial::extensions::SDK_VERSION + 1
        }
    }
    assert!(host.install(&mut a, &Unsupported).is_err());
    let mut ui = Recorder::default();
    a.turn("inspect SDK fixture", &mut ui).unwrap();
    assert_eq!(ui.approvals, ["sdk_inspect"]);
    let requests = server.requests.lock();
    assert!(
        !requests[0]["tools"]
            .to_string()
            .contains("\"name\":\"sdk_inspect\"")
    );
    assert!(
        requests[2]["tools"]
            .to_string()
            .contains("\"name\":\"sdk_inspect\"")
    );
    assert!(
        requests[3]["messages"]
            .to_string()
            .contains("real consumer evidence")
    );
    assert!(
        serde_json::to_string(&a.session().messages())
            .unwrap()
            .contains("artifact://")
    );
    assert_eq!(a.metrics().dynamic_tools_used, 1);
    let path = a.session().path().unwrap().to_owned();
    a.swap_session(Session::ephemeral()).unwrap();
    let resumed = Session::open(&path).unwrap();
    a.swap_session(resumed).unwrap();
    assert!(a.tool_names().iter().any(|n| n == "sdk_inspect"));
}

#[test]
fn extension_batch_registration_is_atomic_including_unloaded_and_core_collisions() {
    use dial::tools::ext::{Tool, ToolContext};
    struct ReadFixture {
        name: &'static str,
        version: u32,
    }
    impl Tool for ReadFixture {
        fn name(&self) -> &str {
            self.name
        }
        fn extension_api_version(&self) -> u32 {
            self.version
        }
        fn schema(&self) -> Value {
            json!({"type":"function","function":{"name":self.name,"description":"Read consumer fixture through the workspace boundary","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}})
        }
        fn needs_approval(&self, _: &Value) -> bool {
            true
        }
        fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
            dial::tools::execute(ctx.workspace, "read", args, 120)
        }
    }
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"load","names":["atomic-good"]})),
        Reply::Call("atomic-good", json!({"path":"fixture.txt"})),
        Reply::Text("atomic SDK complete"),
    ]);
    let e = env(&server.url, "ask");
    std::fs::write(e.project.path().join("fixture.txt"), "atomic real fixture").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let valid = || {
        Arc::new(ReadFixture {
            name: "atomic-good",
            version: 1,
        }) as Arc<dyn Tool>
    };
    assert!(
        a.register_tools(vec![
            valid(),
            Arc::new(ReadFixture {
                name: "read",
                version: 1
            })
        ])
        .is_err()
    );
    assert!(!a.available_tool_names().iter().any(|n| n == "atomic-good"));
    assert!(a.register_tools(vec![valid(), valid()]).is_err());
    assert!(!a.available_tool_names().iter().any(|n| n == "atomic-good"));
    assert!(
        a.register_tools(vec![
            valid(),
            Arc::new(ReadFixture {
                name: "future-tool",
                version: 2
            })
        ])
        .is_err()
    );
    assert!(!a.available_tool_names().iter().any(|n| n == "atomic-good"));
    a.register_tools(vec![valid()]).unwrap();
    assert!(
        a.register_tools(vec![
            Arc::new(ReadFixture {
                name: "second-good",
                version: 1
            }),
            valid()
        ])
        .is_err()
    );
    assert!(!a.available_tool_names().iter().any(|n| n == "second-good"));
    let mut ui = Recorder::default();
    a.turn("use atomically installed fixture tool", &mut ui)
        .unwrap();
    assert_eq!(ui.approvals, ["atomic-good"]);
    assert!(
        server.requests.lock()[2]["messages"]
            .to_string()
            .contains("atomic real fixture")
    );
}
