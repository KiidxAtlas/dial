use super::*;

fn reply(text: &str, finish: &str) -> Reply {
    Reply {
        text: text.into(),
        finish_reason: finish.into(),
        ..Default::default()
    }
}

fn facts() -> LengthFacts {
    LengthFacts {
        requested_tokens: 1024,
        window: 128_000,
        prompt_tokens: 1000,
        model_max_output: None,
    }
}

#[test]
fn only_length_stops_are_truncations() {
    let mut engine = Engine::default();
    assert!(truncation(&mut engine, &reply("done", "stop"), &facts()).is_none());
}

#[test]
fn an_empty_truncation_raises_the_limit() {
    let mut engine = Engine::default();
    assert!(matches!(
        truncation(&mut engine, &reply("", "length"), &facts()),
        Some(Truncation::Raise(raised)) if raised > 1024
    ));
}

#[test]
fn form_failures_are_classified_once_with_harvestable_corrections() {
    let names = vec!["read".to_string()];
    let dropped = reply("", "tool_calls");
    assert_eq!(
        FormFailure::of(&dropped, &names),
        Some(FormFailure::DroppedCall)
    );
    let text = reply(r#"{"name": "read", "arguments": {"path": "a"}}"#, "stop");
    assert_eq!(FormFailure::of(&text, &names), Some(FormFailure::TextCall));
    assert_eq!(
        FormFailure::of(&reply("plain answer", "stop"), &names),
        None
    );
    for failure in [FormFailure::DroppedCall, FormFailure::TextCall] {
        assert!(!failure.correction().is_empty());
        assert!(!failure.kind().is_empty());
    }
    assert!(
        FormFailure::DroppedCall
            .correction()
            .starts_with("Your tool call was unreadable")
    );
}
