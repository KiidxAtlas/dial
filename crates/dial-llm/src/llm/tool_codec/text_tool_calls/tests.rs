use super::*;
use serde_json::json;

fn reply(text: &str) -> Reply {
    Reply {
        text: text.to_string(),
        tool_calls: vec![],
        finish_reason: "stop".into(),
        prompt_tokens: None,
        completion_tokens: None,
        ..Default::default()
    }
}

fn reasoning_only(reasoning: &str) -> Reply {
    let mut r = reply("");
    r.reasoning = reasoning.into();
    apply_from_reasoning(&mut r, &[]);
    r
}

#[test]
fn structured_calls_win_over_text() {
    let mut r = reply("<tool_call>{\"name\":\"x\",\"arguments\":{}}</tool_call>");
    r.tool_calls.push(ToolCall {
        id: "s".into(),
        name: "real".into(),
        arguments: json!({}),
        malformed_arguments: false,
    });
    apply(&mut r, &[]);
    assert_eq!(r.tool_calls.len(), 1);
    assert!(r.text.contains("<tool_call>"));
}

#[test]
fn a_call_that_closes_the_reasoning_is_lifted_when_there_is_no_answer_text() {
    let r = reasoning_only(
        "I should read it.\n<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>\n",
    );
    assert_eq!(r.finish_reason, "tool_calls");
    assert_eq!(r.tool_calls.len(), 1);
    assert_eq!(r.tool_calls[0].arguments, json!({"path": "a.rs"}));
    assert!(r.reasoning.starts_with("I should read it."));
    let kimi = reasoning_only(
        "<|tool_call_begin|>functions.ls:0<|tool_call_argument_begin|>{}<|tool_call_end|>",
    );
    assert_eq!(kimi.tool_calls[0].name, "ls");
}

#[test]
fn reasoning_calls_are_ignored_unless_they_are_complete_and_last() {
    for reasoning in [
        // Text follows the call.
        "<tool_call>{\"name\":\"a\",\"arguments\":{}}</tool_call> Actually, no.",
        // Cut off, so malformed.
        "<tool_call>{\"name\":\"a\",\"arguments\":{\"p\":\"x",
        // Only fenced JSON, which reasoning uses for examples.
        "```json\n{\"name\":\"a\",\"arguments\":{}}\n```",
        "no call here",
    ] {
        let r = reasoning_only(reasoning);
        assert!(r.tool_calls.is_empty(), "{reasoning}");
        assert_eq!(r.finish_reason, "stop", "{reasoning}");
    }
}

#[test]
fn reasoning_calls_never_override_answer_text_or_structured_calls() {
    let call = "<tool_call>{\"name\":\"a\",\"arguments\":{}}</tool_call>";
    let mut with_text = reply("Here is the answer.");
    with_text.reasoning = call.into();
    apply_from_reasoning(&mut with_text, &[]);
    assert!(with_text.tool_calls.is_empty());
    let mut structured = reply("");
    structured.reasoning = call.into();
    structured.tool_calls = vec![ToolCall {
        id: "x".into(),
        name: "b".into(),
        arguments: json!({}),
        malformed_arguments: false,
    }];
    apply_from_reasoning(&mut structured, &[]);
    assert_eq!(structured.tool_calls.len(), 1);
    assert_eq!(structured.tool_calls[0].name, "b");
}

#[test]
fn pythonic_calls_are_lifted_only_for_offered_tools_and_whole_replies() {
    let offered = vec!["read".to_string()];
    let lift = |text: &str| {
        let mut r = reply(text);
        apply_pythonic(&mut r, &offered);
        r
    };
    let r = lift("[read(path=\"a.rs\")]");
    assert_eq!(r.finish_reason, "tool_calls");
    assert_eq!(r.text, "");
    assert_eq!(r.tool_calls[0].name, "read");
    assert_eq!(r.tool_calls[0].arguments, json!({"path": "a.rs"}));
    for text in [
        "[other(path=\"a\")]",
        "I will [read(path=\"a\")]",
        "[1, 2, 3]",
    ] {
        let r = lift(text);
        assert!(r.tool_calls.is_empty(), "{text}");
        assert_eq!(r.text, text);
    }
    let mut structured = reply("[read(path=\"a\")]");
    structured.tool_calls = vec![ToolCall {
        id: "x".into(),
        name: "read".into(),
        arguments: json!({}),
        malformed_arguments: false,
    }];
    apply_pythonic(&mut structured, &offered);
    assert_eq!(structured.tool_calls[0].id, "x");
    let mut none_offered = reply("[read(path=\"a\")]");
    apply_pythonic(&mut none_offered, &[]);
    assert!(none_offered.tool_calls.is_empty());
}
