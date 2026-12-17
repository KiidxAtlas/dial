use super::*;

#[test]
fn tool_dialect_frame_table_covers_every_selectable_dialect() {
    use llm::tool_dialect::ToolDialect;
    let mut table: Vec<&str> = TOOL_DIALECT_FRAMES.iter().map(|(name, _)| *name).collect();
    let mut names = ToolDialect::NAMES.to_vec();
    table.sort_unstable();
    names.sort_unstable();
    assert_eq!(
        table, names,
        "every selectable dialect needs one captured frame"
    );
    assert_eq!(ToolDialect::ALL.len(), ToolDialect::NAMES.len());
    for dialect in ToolDialect::ALL {
        let name = serde_json::to_value(dialect).unwrap();
        assert!(
            ToolDialect::NAMES.contains(&name.as_str().unwrap()),
            "{dialect:?}"
        );
    }
}

#[test]
fn every_dialect_hides_its_frame_from_the_stream_and_replays_arguments_on_the_wire() {
    for (name, frame) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let tools = vec![read_tool_definition()];
        let text = format!("{}{frame}", reasoning_frame(dialect));
        let stream = sse_stream(&text.chars().map(String::from).collect::<Vec<_>>());
        let server = fake::serve(vec![Script::Sse(stream), ok("the file says apricot")]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = tools;
        let mut visible = String::new();
        let reply = local
            .chat(
                None,
                &req,
                5,
                Some(&mut |piece| {
                    visible.push_str(piece);
                    true
                }),
            )
            .unwrap();
        assert!(
            visible.trim().is_empty(),
            "{name}: frame leaked: {visible:?}"
        );
        assert!(reply.text_calls_lifted, "{name}");
        assert_eq!(
            reply.reasoning, "plan",
            "{name}: reasoning mixed with calls"
        );
        assert_eq!(reply.tool_calls.len(), 1, "{name}: {reply:?}");
        assert_eq!(reply.tool_calls[0].name, "read", "{name}");
        assert_eq!(
            reply.tool_calls[0].arguments,
            json!({"path":"<think>file","limit":2}),
            "{name}"
        );
        assert_eq!(
            reply.wire_form,
            llm::messages::WireForm::Dialect(dialect),
            "{name}"
        );
        req.messages.push(llm::assistant_message(&reply));
        req.messages
            .push(llm::tool_message(&reply.tool_calls[0].id, "apricot"));
        assert_eq!(
            local.chat(None, &req, 5, None).unwrap().text,
            "the file says apricot",
            "{name}"
        );
        let requests = server.requests();
        let first = fake::body(&requests[0]);
        assert_eq!(first["tools"], json!([]), "{name}");
        assert!(
            first["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("read"),
            "{name}"
        );
        let second = fake::body(&requests[1]);
        let messages = second["messages"].as_array().unwrap();
        assert_eq!(second["tools"], json!([]), "{name}");
        assert!(
            messages
                .iter()
                .all(|m| m.get("tool_calls").is_none() && m["role"] != "tool"),
            "{name}"
        );
        assert_eq!(messages.last().unwrap()["role"], "user", "{name}");
        assert!(
            messages.last().unwrap()["content"]
                .as_str()
                .unwrap()
                .contains("apricot"),
            "{name}"
        );
        let replayed = messages
            .iter()
            .find(|m| m["role"] == "assistant")
            .and_then(|m| m["content"].as_str())
            .unwrap();
        assert!(
            replayed.contains("<think>file"),
            "{name}: arguments lost on replay: {replayed}"
        );
        assert_eq!(
            req.messages.last().unwrap()["role"],
            "tool",
            "{name}: history rewritten"
        );
    }
}

#[test]
fn every_dialect_keeps_plain_answers_as_text_on_streamed_and_plain_chat() {
    let answer = "the file says apricot";
    for (name, _) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let pieces: Vec<String> = answer.chars().map(String::from).collect();
        let server = fake::serve(vec![Script::Sse(sse_stream(&pieces)), ok(answer)]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = vec![read_tool_definition()];
        let mut visible = String::new();
        let streamed = local
            .chat(
                None,
                &req,
                5,
                Some(&mut |piece| {
                    visible.push_str(piece);
                    true
                }),
            )
            .unwrap();
        let plain = local.chat(None, &req, 5, None).unwrap();
        for reply in [&streamed, &plain] {
            assert_eq!(reply.text, answer, "{name}");
            assert!(
                reply.tool_calls.is_empty() && !reply.text_calls_lifted,
                "{name}: {reply:?}"
            );
        }
        assert_eq!(visible, answer, "{name}");
    }
}

#[test]
fn every_dialect_delivers_an_unoffered_frame_as_text_and_never_executes_it() {
    for (name, frame) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let frame = frame.replace("read", "not_offered");
        let server = fake::serve(vec![Script::Sse(sse_stream(std::slice::from_ref(&frame)))]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = vec![read_tool_definition()];
        let mut visible = String::new();
        let reply = local
            .chat(
                None,
                &req,
                5,
                Some(&mut |piece| {
                    visible.push_str(piece);
                    true
                }),
            )
            .unwrap();
        assert_eq!(reply.text, frame, "{name}");
        assert_eq!(visible, reply.text, "{name}");
        assert!(reply.tool_calls.is_empty(), "{name}");
    }
}

#[test]
fn unoffered_frame_after_leading_unicode_whitespace_stays_text_across_chunks() {
    let pieces = [
        "\u{3000}",
        "<tool",
        "_call>{\"name\":\"not_offered\",\"arguments\":{}}</tool_call>",
    ];
    let server = fake::serve(vec![Script::Sse(sse_stream(&pieces.map(String::from)))]);
    let mut local = backend(endpoint(&format!("{}/v1", server.url)))
        .with_profile(dialect_profile(llm::tool_dialect::ToolDialect::Qwen3));
    let mut req = request();
    req.tools = vec![read_tool_definition()];
    let mut visible = String::new();
    let reply = local
        .chat(
            None,
            &req,
            5,
            Some(&mut |piece| {
                visible.push_str(piece);
                true
            }),
        )
        .unwrap();
    assert_eq!(reply.text, pieces.concat());
    assert_eq!(visible, reply.text);
    assert!(reply.tool_calls.is_empty());
}

#[test]
fn every_dialect_training_example_extends_the_request_sent_on_the_wire() {
    for (name, frame) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let server = fake::serve(vec![ok(frame)]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = vec![read_tool_definition()];
        let reply = local.chat(None, &req, 5, None).unwrap();
        assert_eq!(
            reply.wire_form,
            llm::messages::WireForm::Dialect(dialect),
            "{name}"
        );
        let example = reply
            .wire_form
            .training_example(&req.messages, &req.tools, llm::assistant_message(&reply))
            .unwrap_or_else(|error| panic!("{name}: {error:#}"));
        let captured = fake::body(&server.requests()[0]);
        let sent = captured["messages"].as_array().unwrap();
        let trained = example["messages"].as_array().unwrap();
        assert_eq!(&trained[..sent.len()], sent.as_slice(), "{name}");
        assert_eq!(example["tools"], captured["tools"], "{name}");
    }
}

/// Reference frames, one per selectable dialect, as an illustrative example of the emitted text
/// for `read {"path": "<think>file", "limit": 2}`. They are hand-written from each dialect's
/// documented grammar, not recorded from a model. Adding a dialect requires a row here; the
/// coverage test fails until the table names every entry of `ToolDialect::NAMES`.
const TOOL_DIALECT_FRAMES: &[(&str, &str)] = &[
    (
        "qwen3",
        "<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"<think>file\", \"limit\": 2}}\n</tool_call>",
    ),
    (
        "qwen3-coder",
        "<tool_call>\n<function=read>\n<parameter=path>\n<think>file\n</parameter>\n<parameter=limit>\n2\n</parameter>\n</function>\n</tool_call>",
    ),
    (
        "mistral",
        r#"[TOOL_CALLS][{"name": "read", "arguments": {"path": "<think>file", "limit": 2}}]"#,
    ),
    (
        "llama-json",
        r#"<|python_tag|>{"name": "read", "parameters": {"path": "<think>file", "limit": 2}}"#,
    ),
    (
        "deep-seek",
        "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>read\n```json\n{\"path\": \"<think>file\", \"limit\": 2}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>",
    ),
    (
        "kimi",
        r#"<|tool_calls_section_begin|><|tool_call_begin|>functions.read:0<|tool_call_argument_begin|>{"path": "<think>file", "limit": 2}<|tool_call_end|><|tool_calls_section_end|>"#,
    ),
    (
        "inkling",
        r#"<|message_model|>read<|content_invoke_tool_json|>{"name":"read","args":{"path":"<think>file","limit":2}}<|end_message|>"#,
    ),
    (
        "harmony",
        r#"<|start|>assistant to=functions.read<|channel|>commentary json<|message|>{"path": "<think>file", "limit": 2}<|call|>"#,
    ),
    (
        "glm",
        "<tool_call>read\n<arg_key>path</arg_key>\n<arg_value><think>file</arg_value>\n<arg_key>limit</arg_key>\n<arg_value>2</arg_value>\n</tool_call>",
    ),
    ("pythonic", r#"[read(path="<think>file", limit=2)]"#),
    (
        "fenced-json",
        "```json\n{\"name\": \"read\", \"arguments\": {\"path\": \"<think>file\", \"limit\": 2}}\n```",
    ),
];

fn dialect_named(name: &str) -> llm::tool_dialect::ToolDialect {
    serde_json::from_value(json!(name)).unwrap()
}

/// Reasoning the model emits before its frame. Inkling has its own thinking frame; every other
/// dialect uses the generic `<think>` tags, which the healer turns into reasoning.
fn reasoning_frame(dialect: llm::tool_dialect::ToolDialect) -> &'static str {
    if dialect == llm::tool_dialect::ToolDialect::Inkling {
        "<|message_model|><|content_thinking|>plan<|end_message|>"
    } else {
        "<think>plan</think>"
    }
}

fn dialect_profile(dialect: llm::tool_dialect::ToolDialect) -> llm::profiles::ModelProfile {
    let mut profile = llm::profiles::ModelProfile::minimal("llama-cpp", "gpt-x");
    profile.tool_dialect = Some(dialect);
    profile
}

/// An SSE body with one chunk per piece and a final `stop`.
fn sse_stream(pieces: &[String]) -> String {
    let mut stream = String::new();
    for piece in pieces {
        stream += &format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":piece}}]})
        );
    }
    stream += "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    stream
}
