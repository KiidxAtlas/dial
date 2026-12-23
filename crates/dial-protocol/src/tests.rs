use super::*;
use std::collections::BTreeSet;

fn schema() -> serde_json::Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/rpc-schema.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn consts(schema: &serde_json::Value, def: &str, field: &str) -> BTreeSet<String> {
    schema["$defs"][def]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|variant| variant["properties"][field]["const"].as_str())
        .map(str::to_owned)
        .collect()
}

#[test]
fn method_and_event_tables_are_unique() {
    let methods: BTreeSet<_> = METHODS.iter().map(|m| m.name).collect();
    assert_eq!(methods.len(), METHODS.len(), "duplicate method");
    let events: BTreeSet<_> = EVENTS.iter().collect();
    assert_eq!(events.len(), EVENTS.len(), "duplicate event");
}

#[test]
fn every_event_in_the_schema_is_named_and_carries_the_envelope() {
    let schema = schema();
    let named: BTreeSet<String> = EVENTS.iter().map(|e| (*e).to_owned()).collect();
    assert_eq!(consts(&schema, "event", "event"), named);
    for variant in schema["$defs"]["event"]["oneOf"].as_array().unwrap() {
        for field in ENVELOPE_FIELDS {
            assert!(
                variant["properties"].get(*field).is_some(),
                "{} lacks envelope field {field}",
                variant["properties"]["event"]["const"]
            );
        }
    }
}

#[test]
fn schema_requests_match_the_method_table() {
    let schema = schema();
    let methods: BTreeSet<String> = METHODS.iter().map(|m| m.name.to_owned()).collect();
    let requested = consts(&schema, "request", "method");
    // The schema documents every served method; it may also hold ACP-only or internal entries.
    let missing: Vec<_> = methods.difference(&requested).collect();
    assert!(
        missing.is_empty(),
        "methods missing from schema: {missing:?}"
    );
}

#[test]
fn error_codes_round_trip_and_match_the_schema() {
    for code in ErrorCode::ALL {
        assert_eq!(ErrorCode::parse(code.as_str()), *code);
    }
    assert_eq!(ErrorCode::parse("from_a_newer_engine"), ErrorCode::Failed);
    let schema = schema();
    let documented: Vec<&str> = schema["$defs"]["response"]["oneOf"][1]["properties"]["error"]
        ["properties"]["code"]["x-known-values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let ours: Vec<&str> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(documented, ours);
}

#[test]
fn read_only_classification_is_conservative() {
    assert!(is_read_only("state") && is_read_only("list_sessions"));
    assert!(is_read_only("schedule_log"));
    assert!(!is_read_only("send") && !is_read_only("set_setting"));
    assert!(!is_read_only("set_settings"));
    assert!(!is_read_only("not_a_method"));
    assert!(is_read_only("platform_capabilities"));
    assert!(SUPPORTED_PROTOCOL_VERSIONS.contains(&PROTOCOL_VERSION));
}

#[test]
fn platform_capabilities_and_command_descriptor_round_trip() {
    let caps = PlatformCapabilities {
        os: "macos".into(),
        arch: "aarch64".into(),
        sandbox: CapabilityStatus::available("seatbelt"),
        pty: CapabilityStatus::available("posix_pty"),
        local_inference: CapabilityStatus::available("metal_local"),
        webview_capture: CapabilityStatus::available("wkwebview"),
        vm_hypervisor: CapabilityStatus::available("apple_virtualization"),
        service_manager: CapabilityStatus::available("launchd"),
        notifications: CapabilityStatus::available("user_notifications"),
        learn: CapabilityStatus::requires_setup("not installed", "install dial-learn"),
    };
    let json = serde_json::to_string(&caps).unwrap();
    let decoded: PlatformCapabilities = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, caps);

    let model = ModelCapabilities::default();
    assert_eq!(model.supports_tools, CapabilityState::Unknown);
    assert_eq!(model.supports_parallel_calls, CapabilityState::Unknown);
    assert_eq!(model.supports_images, CapabilityState::Unknown);
    assert_eq!(model.supports_reasoning_control, CapabilityState::Unknown);
    let mut runtimes = std::collections::BTreeMap::new();
    runtimes.insert("python".into(), CapabilityStatus::unknown(None));
    let resolved = ResolvedCapabilities {
        scope: EnvironmentScope::Sandbox,
        model: Some(model),
        runtimes,
        platform: Some(caps),
    };
    let rjson = serde_json::to_string(&resolved).unwrap();
    let rdecoded: ResolvedCapabilities = serde_json::from_str(&rjson).unwrap();
    assert_eq!(rdecoded, resolved);

    let view = OperationView {
        state: OperationState::Waiting,
        reason: Some(WaitingReason::ApprovalRequired),
        available_actions: vec![
            OperationAction::ApproveOnce,
            OperationAction::Deny,
            OperationAction::Cancel,
        ],
    };
    let vjson = serde_json::to_string(&view).unwrap();
    let vdecoded: OperationView = serde_json::from_str(&vjson).unwrap();
    assert_eq!(vdecoded, view);
    assert!(serde_json::from_str::<OperationView>(r#"{"state":"waiting","extra":true}"#).is_err());

    let cmd = CommandDescriptor {
        name: "model".into(),
        usage: "/model [name]".into(),
        description: "Pick active model".into(),
        category: "model".into(),
        aliases: vec![CommandAliasDescriptor {
            name: "switch".into(),
            category: "model".into(),
        }],
        during_turn: CommandDuringTurn::Now,
        availability: CommandAvailability::Always,
        visible: true,
        everyday: true,
        expert_workflow: false,
        cli: Some("--model".into()),
        subcommands: vec!["restart".into()],
        note: None,
    };
    let cmd_json = serde_json::to_string(&cmd).unwrap();
    let decoded_cmd: CommandDescriptor = serde_json::from_str(&cmd_json).unwrap();
    assert_eq!(decoded_cmd, cmd);
}
