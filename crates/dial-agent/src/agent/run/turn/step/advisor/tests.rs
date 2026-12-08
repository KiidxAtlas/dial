use super::*;

#[test]
fn only_completed_single_action_replies_cross_the_handoff() {
    let reply = |text: &str, finish: &str| llm::Reply {
        text: text.into(),
        finish_reason: finish.into(),
        reasoning: "untrusted advisor reasoning".into(),
        ..Default::default()
    };
    let valid = r#"{"next_action":"Draft the email, citing the dates already identified."}"#;
    for (text, finish) in [
        (r#"{"next_action":null}"#, "stop"),
        (r#"{"next_action":""}"#, "stop"),
        (r#"{"next_action":"one\ntwo"}"#, "stop"),
        (r#"{"next_action":"Draft it.","tool":"shell"}"#, "stop"),
        (r#"{"next_action":["one","two"]}"#, "stop"),
        ("Draft it.", "stop"),
        (valid, "length"),
        (valid, "refusal"),
    ] {
        assert_eq!(next_action(reply(text, finish)), None);
    }
    let mut unexpected_call = reply(valid, "stop");
    unexpected_call.tool_calls.push(ToolCall {
        id: "advisor-test".into(),
        name: "read".into(),
        arguments: json!({"path":"spec.md"}),
        malformed_arguments: false,
    });
    assert_eq!(next_action(unexpected_call), None);
    assert_eq!(
        next_action(reply(valid, "stop")).as_deref(),
        Some("Draft the email, citing the dates already identified.")
    );
}
