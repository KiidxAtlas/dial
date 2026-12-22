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
fn only_stalled_or_raised_truncations_are_setbacks() {
    let mut engine = Engine::default();
    // No room to raise the limit, so each cut-off reply is continued.
    let facts = LengthFacts {
        model_max_output: Some(1024),
        ..facts()
    };
    for part in 0..3 {
        let text = format!("finding {part} is new. ");
        let step = truncation(&mut engine, &reply(&text, "length"), &facts).unwrap();
        assert!(matches!(step, Truncation::Continue { .. }), "{part}");
        assert!(!step.is_setback(&engine), "{part}");
    }
    let stalled = (0..4).any(|_| {
        truncation(&mut engine, &reply("finding 2 is new. ", "length"), &facts)
            .is_some_and(|step| step.is_setback(&engine))
    });
    assert!(stalled, "a repeated fragment must start to count");
    assert!(Truncation::Raise(2048).is_setback(&engine));
    assert!(!Truncation::Stop("done".into()).is_setback(&engine));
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
