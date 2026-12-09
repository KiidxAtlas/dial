use super::*;
use serde_json::json;

struct EchoPack;

impl HostToolProvider for EchoPack {
    fn pack(&self) -> HostToolPackDescriptor {
        HostToolPackDescriptor {
            pack_id: "desktop.browser".into(),
            version: "0.1.0".into(),
            tools: vec![HostToolSpec {
                name: "desktop_browser_url".into(),
                description: "Read active Desktop Browser panel URL".into(),
                parameters: json!({"type": "object", "properties": {}}),
                timeout_ms: Some(10_000),
                read_only: false,
                defer_loading: false,
                may_modify_workspace: None,
            }],
        }
    }

    fn invoke(&self, call: &HostToolCall) -> HostToolReply {
        HostToolReply::ok_text(&call.call_id, format!("handled:{}", call.name))
    }
}

#[test]
fn registry_rejects_duplicate_tools_and_dispatches_calls() {
    let mut reg = HostToolRegistry::new();
    reg.register(Box::new(EchoPack)).unwrap();
    assert!(reg.register(Box::new(EchoPack)).is_err());

    let params = reg.registration_params();
    assert_eq!(params["tools"].as_array().unwrap().len(), 1);

    let ok = reg.dispatch(&HostToolCall {
        call_id: "c1".into(),
        name: "desktop_browser_url".into(),
        arguments: json!({}),
    });
    assert!(!ok.is_error);
    assert_eq!(ok.output.as_deref(), Some("handled:desktop_browser_url"));

    let missing = reg.dispatch(&HostToolCall {
        call_id: "c2".into(),
        name: "nonexistent".into(),
        arguments: json!({}),
    });
    assert!(missing.is_error);
}
