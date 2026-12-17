use super::*;

#[test]
fn image_references_reach_both_provider_wire_formats() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=").unwrap();
    std::fs::write(root.path().join("tiny.png"), &png).unwrap();
    let mut reference =
        llm::images::user_attachment(root.path(), std::path::Path::new("tiny.png")).unwrap();
    reference["show_path"] = json!(true);
    let label = r#"[Attached image file: "tiny.png"]"#;
    let message = json!({
        "role": "user",
        "content": "Describe @tiny.png",
        "dial_images": [reference],
    });
    assert!(!message.to_string().contains("base64"));
    for (anthropic, vision) in [
        (false, Some(true)),
        (true, Some(true)),
        (false, None),
        (true, None),
    ] {
        let response = if anthropic {
            fake::json(
                200,
                &json!({"content":[{"type":"text","text":"pixel"}],"stop_reason":"end_turn"}),
            )
        } else {
            ok("pixel")
        };
        let server = fake::serve(vec![response]);
        let kind = if anthropic {
            anthropic_endpoint(&server.url)
        } else {
            endpoint(&server.url)
        };
        let mut remote = backend(kind).with_metadata(llm::catalog::ModelMetadata {
            vision,
            ..Default::default()
        });
        let mut req = request();
        req.messages = vec![message.clone()];
        assert_eq!(remote.chat(None, &req, 5, None).unwrap().text, "pixel");
        let body = fake::body(&server.requests()[0]);
        let parts = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts[1]["text"], label);
        let image = &parts[2];
        let observation = remote.wire_observation().unwrap();
        assert_eq!(observation.boundary, "final_provider_wire");
        assert!(observation.payload_bytes > png.len());
        assert_eq!(
            observation.payload_sha256,
            Sha256::digest(serde_json::to_vec(&body).unwrap())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        if anthropic {
            assert_eq!(image["type"], "image");
            assert_eq!(image["source"]["media_type"], "image/png");
            assert_eq!(image["source"]["data"], STANDARD.encode(&png));
        } else {
            assert_eq!(image["type"], "image_url");
            assert_eq!(
                image["image_url"]["url"],
                format!("data:image/png;base64,{}", STANDARD.encode(&png))
            );
        }
        assert!(!body.to_string().contains("dial_images"));
    }
    let server = fake::serve(vec![ok("text only")]);
    let mut remote = backend(endpoint(&server.url)).with_metadata(llm::catalog::ModelMetadata {
        vision: Some(false),
        ..Default::default()
    });
    let mut req = request();
    req.messages = vec![message];
    let mut notices = Vec::new();
    remote
        .chat_with_control(
            None,
            &req,
            5,
            None,
            &mut |text| notices.push(text.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("cannot view images"))
    );
    let content = fake::body(&server.requests()[0])["messages"][0]["content"].clone();
    assert!(content.as_str().unwrap().starts_with("Describe @tiny.png"));
    let text = content.as_str().unwrap();
    assert!(
        text.contains("not viewable by this model") && text.contains("image/png"),
        "{text}"
    );
    assert!(!content.to_string().contains("image_url"));
    assert!(!text.contains("Attached image file"));
}
#[test]
fn anthropic_opus_receives_screenshot_pixels_after_tool_results() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(32, 32, image::Rgb([12u8, 143, 201]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let screenshot = llm::images::inline_attachment(&png).unwrap();
    let endpoint_reply =
        json!({"content":[{"type":"text","text":"received"}],"stop_reason":"end_turn"});
    let server = fake::serve(vec![
        Script::Sse(anthropic_sse(&thinking_tool_events())),
        fake::json(200, &endpoint_reply),
        fake::json(200, &endpoint_reply),
    ]);
    let mut remote = backend(ProviderKind::AnthropicEndpoint {
        base_url: server.url.clone(),
        model: "claude-opus-4-6".into(),
        api_key: None,
    });
    let mut req = request();
    req.tools = vec![read_tool_definition()];
    let reply = remote.chat(None, &req, 5, Some(&mut |_| true)).unwrap();
    let call = &reply.tool_calls[0];
    let mut result = llm::tool_message(&call.id, "Screenshot captured");
    result["dial_images"] = json!([screenshot]);
    req.messages.push(llm::assistant_message(&reply));
    req.messages.push(result);

    remote.chat(None, &req, 5, None).unwrap();
    let mut text_only = remote.with_metadata(llm::catalog::ModelMetadata {
        vision: Some(false),
        ..Default::default()
    });
    let mut notices = Vec::new();
    text_only
        .chat_with_control(
            None,
            &req,
            5,
            None,
            &mut |notice| notices.push(notice.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(notices.iter().any(|n| n.contains("cannot view images")));

    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    for (request, vision) in requests[1..].iter().zip([true, false]) {
        let body = fake::body(request);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[1]["content"][0]["signature"], "signed-block");
        assert_eq!(messages[2]["role"], "user");
        let result = &messages[2]["content"][0];
        assert_eq!(result["type"], "tool_result");
        assert_eq!(result["tool_use_id"], call.id);
        assert_eq!(result["content"], "Screenshot captured");
        assert_eq!(messages[3]["role"], "user");
        let content = &messages[3]["content"];
        if vision {
            assert_eq!(content.as_array().unwrap().len(), 1);
            assert_eq!(content[0]["type"], "image");
            assert_eq!(content[0]["source"]["type"], "base64");
            assert_eq!(content[0]["source"]["media_type"], "image/png");
            let sent = STANDARD
                .decode(content[0]["source"]["data"].as_str().unwrap())
                .unwrap();
            assert_eq!(sent, png);
        } else {
            // Anthropic's cache marker can wrap plain text in a text block.
            let text = if let Some(blocks) = content.as_array() {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks[0]["type"], "text");
                blocks[0]["text"].as_str().unwrap()
            } else {
                content.as_str().unwrap()
            };
            assert!(text.contains("not viewable by this model"));
        }
        assert!(!body.to_string().contains("dial_images"));
    }
}
#[test]
fn stale_image_notice_is_once_per_conversation_with_stable_wire_history() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("shot.png");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\noriginal").unwrap();
    let reference = llm::images::attachment(root.path(), Path::new("shot.png")).unwrap();
    std::fs::write(&image, b"\x89PNG\r\n\x1a\nreplacement").unwrap();
    let server = fake::serve(vec![ok("first"), ok("second"), ok("third")]);
    let mut remote = backend(endpoint(&server.url)).with_session_id("one");
    let mut req = request();
    req.messages = vec![json!({"role":"user","content":"inspect","dial_images":[reference]})];
    let mut notices = Vec::new();
    // Compaction and ordinary requests share notice state.
    remote.prepare_compaction_request(&req, &mut |n| notices.push(n.to_owned()));
    for _ in 0..2 {
        remote
            .chat_with_control(
                None,
                &req,
                5,
                None,
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
    }
    assert_eq!(notices.len(), 1);
    remote = remote.with_session_id("two");
    remote
        .chat_with_control(
            None,
            &req,
            5,
            None,
            &mut |n| notices.push(n.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(notices.len(), 2, "a new conversation gets its own warning");
    let requests = server.requests();
    assert_eq!(
        fake::body(&requests[0])["messages"],
        fake::body(&requests[1])["messages"]
    );
    let content = fake::body(&requests[0])["messages"][0]["content"].clone();
    assert_eq!(
        content,
        "inspect\n\n[Image unavailable: shot.png; changed; reattach]"
    );
    assert!(!fake::body(&requests[0]).to_string().contains("image_url"));
}
