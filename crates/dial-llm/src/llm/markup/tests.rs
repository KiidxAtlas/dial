use super::*;
use crate::llm::Reply;
use crate::llm::tool_dialect::ToolDialect;
use serde_json::json;

fn dialect_healer() -> Healer {
    Healer::for_dialect(Some(ToolDialect::Qwen3))
}

#[test]
fn a_closing_tag_without_an_opener_ends_the_reasoning_before_a_dialect_call() {
    let call = "<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"<think>a</think>.rs\"}}\n</tool_call>";
    let text = format!("  Plan: read it.\n</think>\n{call}");
    let (visible, reasoning) = dialect_healer().rewrite(&text);
    assert_eq!(visible, format!("  \n{call}"));
    assert_eq!(reasoning, "Plan: read it.\n");

    let mut reply = Reply {
        text: visible,
        finish_reason: "stop".into(),
        ..Default::default()
    };
    let tool = json!({"type":"function","function":{"name":"read","parameters":{
        "type":"object","properties":{"path":{"type":"string"}}
    }}});
    ToolDialect::Qwen3.lift(&mut reply, &[tool]);
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(
        reply.tool_calls[0].arguments,
        json!({"path": "<think>a</think>.rs"})
    );
}

#[test]
fn only_the_first_tag_of_a_dialect_reply_can_be_an_orphan_close() {
    // Without a selected dialect the tag is dropped and the text stays visible, as before.
    assert_eq!(
        rewrite("plan</think>Answer"),
        ("planAnswer".to_owned(), String::new())
    );
    for (text, visible, reasoning) in [
        ("plan</think>Answer", "Answer", "plan"),
        ("plan</thinking> Answer", " Answer", "plan"),
        ("<think>a</think>b</think>c", "bc", "a"),
        ("</think>Answer", "Answer", ""),
    ] {
        assert_eq!(
            dialect_healer().rewrite(text),
            (visible.to_owned(), reasoning.to_owned()),
            "{text}"
        );
    }
}
