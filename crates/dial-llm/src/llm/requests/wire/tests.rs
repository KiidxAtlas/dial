use super::*;
use serde_json::json;

#[test]
fn provider_sections_measure_values_without_fingerprint_framing() {
    let body = json!({"system":"fixed\nα", "tools":[], "messages":[
        {"role":"user","content":"hello"},
        {"role":"assistant","content":[{"type":"text","text":"private"}]}
    ]});
    let mut tracker = Tracker::default();
    let bytes = serde_json::to_vec(&body).unwrap();
    tracker.observe(&bytes, None, false, "http");
    let observation = tracker.latest().unwrap();
    assert_eq!(observation.payload_bytes, bytes.len());
    assert_eq!(
        observation.sections.system_bytes,
        json_bytes(&body["system"])
    );
    assert_eq!(observation.sections.tool_schema_bytes, 2);
    assert_eq!(
        observation.sections.history_bytes,
        json_bytes(&body["messages"])
    );
    assert!(
        !serde_json::to_string(&observation)
            .unwrap()
            .contains("private")
    );
}

#[test]
fn wire_changes_include_images_tools_and_signed_bytes_without_retaining_content() {
    let mut tracker = Tracker::default();
    let mut body = json!({"model":"fixture", "messages":[{"role":"system","content":"fixed"},{"role":"user","content":[{"image_url":{"url":"data:image/png;base64,AAAA"}}]}],"tools":[]});
    tracker.observe(&serde_json::to_vec(&body).unwrap(), None, false, "http");
    assert_eq!(tracker.latest().unwrap().invalidation, "initial");
    tracker.observe(
        &serde_json::to_vec_pretty(&body).unwrap(),
        None,
        false,
        "http",
    );
    let same = tracker.latest().unwrap();
    assert_eq!(same.common_prompt_bytes, same.prompt_bytes);
    body["messages"][1]["content"][0]["image_url"]["url"] = json!("data:image/png;base64,BBBB");
    tracker.observe(&serde_json::to_vec(&body).unwrap(), None, false, "http");
    let changed = tracker.latest().unwrap();
    assert_eq!(changed.invalidation, "prompt_changed");
    assert_eq!(changed.changed_part, Some("messages"));
    body["tools"] = json!([{"name":"added"}]);
    tracker.observe(&serde_json::to_vec(&body).unwrap(), None, false, "http");
    assert_eq!(tracker.latest().unwrap().changed_part, Some("tools"));
    tracker.observe(&serde_json::to_vec(&body).unwrap(), None, false, "http");
    assert_eq!(tracker.latest().unwrap().changed_part, None);
    assert!(changed.common_prompt_bytes > 0 && changed.common_prompt_bytes < changed.prompt_bytes);
    assert!(!serde_json::to_string(&changed).unwrap().contains("BBBB"));
}
#[test]
fn transport_switch_and_chained_delta_keep_the_full_prompt_comparison() {
    let mut tracker = Tracker::default();
    let mut body = json!({"model":"m","instructions":"fixed","tools":[],"input":[{"role":"user","content":"a"}]});
    tracker.observe(
        &serde_json::to_vec(&body).unwrap(),
        None,
        false,
        "websocket",
    );
    body["input"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"user","content":"b"}));
    // The chained wire carries only the delta, yet the full prompt still extends the last one.
    let delta =
        json!({"model":"m","previous_response_id":"r1","input":[{"role":"user","content":"b"}]});
    tracker.observe(
        &serde_json::to_vec(&delta).unwrap(),
        Some(&body),
        true,
        "websocket",
    );
    let chained = tracker.latest().unwrap();
    assert_eq!((chained.invalidation, chained.chained), ("none", true));
    assert!(chained.payload_bytes < chained.prompt_bytes);
    assert_eq!(chained.sections.history_bytes, json_bytes(&body["input"]));
    body["input"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"user","content":"c"}));
    tracker.observe(&serde_json::to_vec(&body).unwrap(), None, false, "http");
    let switched = tracker.latest().unwrap();
    assert_eq!(switched.invalidation, "transport_changed");
    assert!(switched.common_prompt_bytes > 0);
}
#[test]
fn nested_scopes_restore_owner() {
    let outer = Shared::default();
    let inner = Shared::default();
    let _outer = Scope::enter(outer.clone());
    {
        let _inner = Scope::enter(inner.clone());
        record(b"{}", "http");
    }
    assert!(outer.lock().latest().is_none());
    record(b"{}", "http");
    assert!(outer.lock().latest().is_some() && inner.lock().latest().is_some());
}
#[test]
fn the_per_request_billing_attestation_is_not_a_prompt_change() {
    let header = |cch: &str| {
        format!("x-anthropic-billing-header: cc_version=2.1.290.abc; cc_entrypoint=cli; cch={cch};")
    };
    let body = |cch: &str, tail: &str| {
        json!({"model":"m","system":[{"type":"text","text":header(cch)},{"type":"text","text":"fixed"}],
               "messages":[{"role":"user","content":tail}]})
    };
    let mut tracker = Tracker::default();
    tracker.observe(
        &serde_json::to_vec(&body("1a2b3", "a")).unwrap(),
        None,
        false,
        "http",
    );
    tracker.observe(
        &serde_json::to_vec(&body("9f8e7", "a")).unwrap(),
        None,
        false,
        "http",
    );
    let same = tracker.latest().unwrap();
    assert_eq!(same.invalidation, "none");
    assert_eq!(same.common_prompt_bytes, same.prompt_bytes);
    // A real change in the system text after the header is still reported.
    let mut changed = body("9f8e7", "a");
    changed["system"][1]["text"] = json!("different");
    tracker.observe(&serde_json::to_vec(&changed).unwrap(), None, false, "http");
    assert_eq!(tracker.latest().unwrap().invalidation, "prompt_changed");
}

#[test]
fn the_kept_body_is_the_whole_request_within_a_limit() {
    let mut tracker = Tracker::default();
    let body = json!({"model":"fixture","reasoning_effort":"low","messages":[]});
    let bytes = serde_json::to_vec(&body).unwrap();
    tracker.observe(&bytes, None, false, "http");
    assert_eq!(tracker.body(), Some(body.clone()));
    // A chained delta stands for the full prompt it continues.
    tracker.observe(b"{}", Some(&body), true, "websocket");
    assert_eq!(tracker.body(), Some(body));
    let large = json!({"model":"fixture","messages":["x".repeat(MAX_KEPT_BODY)]});
    let bytes = serde_json::to_vec(&large).unwrap();
    tracker.observe(&bytes, Some(&large), false, "http");
    assert_eq!(tracker.body(), None);
}
