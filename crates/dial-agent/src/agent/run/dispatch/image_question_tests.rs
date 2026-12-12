use super::*;
#[cfg(unix)]
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;

#[cfg(unix)]
#[test]
fn pre_tool_use_hook_denies_image_questions_like_plain_reads() {
    let overlay = r#"
[[hooks]]
event = "pre_tool_use"
matcher = "read"
command = ["sh", "-c", "cat >/dev/null; printf '%s' '{\"decision\":\"block\",\"reason\":\"read gate\"}'"]
timeout_secs = 5
"#;
    struct Quiet;
    impl Ui for Quiet {}
    with_agent(overlay, |agent| {
        let mut backend = agent.backend.take().unwrap();
        for path in ["img.png", "img.png?q=what+is+this"] {
            let output = agent.dispatch(
                &mut backend,
                &ToolCall {
                    id: path.into(),
                    name: "read".into(),
                    arguments: json!({"path": path}),
                    malformed_arguments: false,
                },
                &mut Quiet,
            );
            assert!(output.is_error, "{path}: {}", output.text);
            assert!(output.text.contains("read gate"), "{path}: {}", output.text);
        }
        agent.backend = Some(backend);
    });
}

#[test]
fn only_image_paths_with_a_question_are_image_questions() {
    let read = |path: &str| ToolCall {
        id: String::new(),
        name: "read".into(),
        arguments: json!({"path": path}),
        malformed_arguments: false,
    };
    assert_eq!(
        image_question(&read("photos/cat.jpg?q=what breed")),
        Some(("photos/cat.jpg", "what breed"))
    );
    assert_eq!(image_question(&read("notes.md?q=x")), None);
    assert_eq!(image_question(&read("photos/cat.jpg")), None);
}

/// A main model without audio input gets what the Hearing (`listen`) role heard, and the Hearing
/// model receives the actual clip natively.
#[test]
fn the_hearing_role_hears_tool_audio_for_a_main_model_without_audio() {
    use base64::Engine;
    let reply = |text: &str| {
        crate::llm::fake::json(
            200,
            &json!({"id":"r","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":text},"finish_reason":"stop"}]}),
        )
    };
    let fake = crate::llm::fake::serve_chat_with_optional_probes(vec![reply(
        "At 0.4 s a two-note door chime, fairly sure; no speech.",
    )]);
    let overlay = format!(
        "[model_roles.listen]\nprovider = \"gemini\"\nmodel = \"gemini-2.5-flash\"\nbase_url = \"{}\"\nprotocol = \"chat-completions\"\napi_key_env = \"HOME\"\n\n[model_profiles.hear]\nprovider = \"gemini\"\nmodel = \"gemini-2.5-flash\"\n[model_profiles.hear.capabilities]\naudio = true\n",
        fake.url
    );
    with_agent(&overlay, |agent| {
        let backend = agent.backend.take().unwrap();
        assert!(
            !backend.accepts_media_input().audio,
            "fixture main model must be deaf"
        );
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        wav.resize(64, 7);
        let mut output = ToolOutput {
            execution: Default::default(),
            data: Some(
                json!({"audio":[{"label":"System audio replay audio","media_type":"audio/wav","encoding":"base64","data":base64::engine::general_purpose::STANDARD.encode(&wav)}]}),
            ),
            text: "System audio 12:00:01: (sound: door bell 0.60)".into(),
            is_error: false,
        };
        let call = ToolCall {
            id: "s".into(),
            name: "read".into(),
            arguments: json!({"path":"sys://screen/sound/1"}),
            malformed_arguments: false,
        };
        capture_output_image(&agent.workspace, &call, &mut output).unwrap();
        agent.hear_tool_audio(&backend, &mut output);
        assert!(
            output.text.starts_with("System audio 12:00:01"),
            "{}",
            output.text
        );
        assert!(
            output.text.contains("[Heard by the listen role ("),
            "{}",
            output.text
        );
        assert!(
            output.text.contains("two-note door chime"),
            "{}",
            output.text
        );
        assert!(output.data.as_ref().unwrap().get("dial_media").is_none());
        agent.backend = Some(backend);
    });
    let requests = fake.requests();
    let body = crate::llm::fake::body(requests.last().unwrap());
    let content = &body["messages"][0]["content"];
    assert!(
        content[0]["text"]
            .as_str()
            .unwrap()
            .contains("door bell 0.60")
    );
    assert_eq!(content[1]["text"], "Clip: System audio replay audio");
    assert_eq!(content[2]["type"], "input_audio");
    assert_eq!(content[2]["input_audio"]["format"], "wav");
}

#[test]
fn without_a_hearing_model_the_agent_is_told_how_to_get_one() {
    with_agent("", |agent| {
        let backend = agent.backend.take().unwrap();
        let mut output = ToolOutput {
            execution: Default::default(),
            data: Some(json!({"dial_media":[{"kind":"audio","label":"clip"}]})),
            text: "view".into(),
            is_error: false,
        };
        agent.hear_tool_audio(&backend, &mut output);
        assert!(output.text.contains("[Audio not heard:"), "{}", output.text);
        assert!(
            output.text.contains("Hearing (`listen`)"),
            "{}",
            output.text
        );
        // The clip reference stays so the published result can still say it was not sent.
        assert!(output.data.as_ref().unwrap()["dial_media"].is_array());
        // Results without audio are untouched.
        let mut plain = ToolOutput::ok("plain".into());
        agent.hear_tool_audio(&backend, &mut plain);
        assert_eq!(plain.text, "plain");
        agent.backend = Some(backend);
    });
}
