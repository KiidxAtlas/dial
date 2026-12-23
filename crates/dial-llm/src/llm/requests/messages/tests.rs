use super::*;
use serde_json::json;

#[test]
fn removes_only_bookkeeping_and_preserves_evidence_text() {
    let original = json!({"role":"tool","content":"answer [artifact://proof]","tool_call_id":"1",
        "dial_evidence":{"artifact":"artifact://proof"},"dial_recall":"notes",
        "dial_transient":true,"unknown":"reject me","dial_turn_draft":{"original":"typed"},
        "dial_mode_notice":true,"dial_client_context":true,"dial_identity_context":true,
        "dial_sent_note":"user|dial_mode_notice=true",
        "dial_type":{"id":"board"},"dial_structured_text":true,
        "dial_checkpoint":{"session":"session-id","turn":3},
        "dial_identity_name":"Atlas",
        "dial_omni":"Retrieval: focused search",
        "dial_execution":{"changed_paths":[],"effects":"known","status":null},
        "dial_result_origin":{"kind":"duplicate","call_id":"1"},
        "dial_model_content":"compact","dial_model_tool_calls":[],"dial_file_handles":{"root":"/private","paths":["long/path"]},
        "dial_images":[{"url":"artifact://image"}],
        "dial_provider_content":[{"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}}]});
    let projected = canonical(&original);
    assert!(projected.get("dial_evidence").is_none());
    assert!(projected.get("dial_transient").is_none());
    assert!(projected.get("dial_mode_notice").is_none());
    assert!(projected.get("dial_client_context").is_none());
    assert!(projected.get("dial_identity_context").is_none());
    assert!(projected.get("dial_sent_note").is_none());
    assert!(projected.get("dial_recall").is_none());
    assert!(projected.get("dial_turn_draft").is_none());
    assert!(projected.get("dial_type").is_none());
    assert!(projected.get("dial_structured_text").is_none());
    assert!(projected.get("dial_checkpoint").is_none());
    assert!(projected.get("dial_identity_name").is_none());
    assert!(projected.get("dial_omni").is_none());
    assert!(projected.get("dial_execution").is_none());
    assert!(projected.get("dial_result_origin").is_none());
    assert!(projected.get("dial_model_content").is_none());
    assert!(projected.get("dial_model_tool_calls").is_none());
    assert!(projected.get("dial_file_handles").is_none());
    assert_eq!(projected["content"], original["content"]);
    assert_eq!(projected["unknown"], "reject me");
    assert_eq!(projected["dial_images"], original["dial_images"]);
    assert_eq!(
        projected["dial_provider_content"],
        original["dial_provider_content"]
    );
    assert!(original.get("dial_evidence").is_some());
}

#[test]
fn strip_wire_bookkeeping_removes_every_dial_property_on_chat_completions_wire() {
    let user_notice = json!({
        "role": "user",
        "content": "<dial-notice kind=\"session_mode\">Plan mode is on</dial-notice>",
        "dial_transient": true,
        "dial_mode_notice": true,
        "dial_client_context": true,
        "dial_identity_context": true,
        "dial_portable_rules": true,
        "dial_reminder": "reasoning",
        "dial_research_cue": true,
        "dial_future_marker": {"nested": 1},
        "dial_provider_content": [{"type": "text", "text": "opaque"}],
        "dial_images": [{"url": "artifact://img"}],
        "unknown": "keep for schema validation"
    });
    let mut stripped = user_notice.clone();
    strip_wire_bookkeeping(&mut stripped);
    assert_eq!(
        stripped,
        json!({
            "role": "user",
            "content": "<dial-notice kind=\"session_mode\">Plan mode is on</dial-notice>",
            "unknown": "keep for schema validation"
        })
    );

    let req = crate::llm::Chat {
        messages: vec![
            json!({"role": "system", "content": "policy", "dial_prompt_band": "stable"}),
            json!({
                "role": "user",
                "content": "hi",
                "dial_transient": true,
                "dial_mode_notice": true,
                "dial_client_context": true,
                "dial_portable_rules": true,
                "dial_future_marker": true
            }),
        ],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let original = req.messages.clone();
    let body = crate::llm::request_body("llama-3.3-70b-versatile", &req, 5, false).unwrap();
    let wire_messages = body["messages"].as_array().unwrap();
    assert_eq!(
        wire_messages[0],
        json!({"role": "system", "content": "policy"})
    );
    assert_eq!(wire_messages[1], json!({"role": "user", "content": "hi"}));
    assert!(wire_messages.iter().all(|message| {
        message
            .as_object()
            .unwrap()
            .keys()
            .all(|key| !key.starts_with("dial_"))
    }));
    assert_eq!(req.messages, original);
}

#[test]
fn local_prefix_is_merged_without_moving_guidance_or_tool_history() {
    let messages = vec![
        json!({"role":"system","content":"policy"}),
        json!({"role":"developer","content":"workspace"}),
        json!({"role":"user","content":[{"type":"text","text":"inspect"},
            {"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}}]}),
        json!({"role":"assistant","content":null,"tool_calls":[{"id":"c1",
            "type":"function","function":{"name":"read","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"c1","content":"file"}),
        json!({"role":"system","content":"steer","dial_transient":true}),
        json!({"role":"developer","content":"continue"}),
    ];
    let original = messages.clone();
    let wire = local(&messages).unwrap();
    assert_eq!(
        wire[0],
        json!({"role":"system","content":"policy\n\nworkspace"})
    );
    assert_eq!(&wire[1..4], &messages[2..5]);
    assert_eq!(
        wire[4],
        json!({"role":"user","content":"steer","dial_transient":true})
    );
    assert_eq!(wire[5], json!({"role":"user","content":"continue"}));
    assert_eq!(messages, original);
    assert_eq!(local(&wire).unwrap(), wire);
    assert_eq!(
        WireForm::SingleSystemPrefix
            .apply(&messages)
            .unwrap()
            .as_ref(),
        &wire
    );
}

#[test]
fn local_preserves_empty_and_already_compatible_conversations() {
    for messages in [
        vec![],
        vec![json!({"role":"user","content":"hello"})],
        vec![
            json!({"role":"system","content":""}),
            json!({"role":"user","content":"hello"}),
        ],
    ] {
        assert_eq!(local(&messages).unwrap(), messages);
        assert!(matches!(
            WireForm::SingleSystemPrefix.apply(&messages).unwrap(),
            std::borrow::Cow::Borrowed(_)
        ));
    }
}

#[test]
fn local_transient_guidance_ends_the_system_prefix() {
    let wire = local(&[
        json!({"role":"system","content":"steer","dial_transient":true}),
        json!({"role":"system","content":"later"}),
    ])
    .unwrap();
    assert_eq!(
        wire.iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["user", "user"]
    );
    assert_eq!(wire[0]["content"], "steer");
    assert_eq!(wire[1]["content"], "later");
}

#[test]
fn local_rejects_invalid_system_content_instead_of_losing_it() {
    for content in [Value::Null, json!(42), json!({"text":"policy"})] {
        assert!(local(&[json!({"role":"system","content":content})]).is_err());
        assert!(
            WireForm::SingleSystemPrefix
                .apply(&[json!({"role":"system","content":content})])
                .is_err()
        );
    }
}

#[test]
fn result_origin_is_removed_from_canonical_and_in_place_forms() {
    let tool = json!({"role":"tool","tool_call_id":"c2","content":"[Not executed: ...]",
        "dial_result_origin":{"kind":"duplicate","call_id":"c1"},"dial_execution_status":"ok"});
    let mut in_place = tool.clone();
    canonicalize(&mut in_place);
    assert!(in_place.get("dial_result_origin").is_none());
    assert_eq!(canonical(&tool), in_place);
    assert!(tool.get("dial_result_origin").is_some());
}

#[test]
fn training_examples_for_plain_forms_record_the_sent_messages_and_target() {
    let context = vec![
        json!({"role":"system","content":"policy"}),
        json!({"role":"developer","content":"workspace"}),
        json!({"role":"user","content":"inspect","dial_evidence":{"artifact":"a"}}),
    ];
    let target = json!({"role":"assistant","content":"done","dial_recall":"notes"});
    let tools = [json!({"type":"function","function":{"name":"read"}})];
    for form in [WireForm::Canonical, WireForm::SingleSystemPrefix] {
        let sent = form.apply(&context).unwrap();
        let mut expected: Vec<Value> = sent.iter().map(canonical).collect();
        expected.push(canonical(&target));
        assert_eq!(
            form.training_example(&context, &tools, target.clone())
                .unwrap(),
            json!({"messages":expected,"tools":tools}),
            "form={form:?}"
        );
    }
    let wire = WireForm::SingleSystemPrefix
        .training_example(&context, &[], target)
        .unwrap();
    assert_eq!(
        wire["messages"][0],
        json!({"role":"system","content":"policy\n\nworkspace"})
    );
    assert_eq!(wire["messages"][1]["role"], "user");
}

#[test]
fn tool_dialect_routes_capture_only_when_nothing_changes_the_projected_request() {
    use crate::llm::profiles::ModelProfile;
    use crate::llm::tool_dialect::ToolDialect;
    assert_eq!(local_wire_form(None), WireForm::SingleSystemPrefix);
    let plain = ModelProfile::minimal("llama-cpp", "model");
    assert_eq!(local_wire_form(Some(&plain)), WireForm::SingleSystemPrefix);
    type Change = fn(&mut ModelProfile);
    let changes: [(&str, Change); 5] = [
        ("forced tool choice", |p| p.force_tool_choice_none = true),
        ("serial calls", |p| {
            p.capabilities.parallel_tool_calls = Some(false)
        }),
        ("strict schemas", |p| p.capabilities.strict_tools = true),
        ("native repair", |p| p.tool_repair = true),
        ("docker schema rewrite", |p| {
            p.provider = "docker-model-runner".into()
        }),
    ];
    for &dialect in ToolDialect::ALL {
        let mut profile = ModelProfile::minimal("llama-cpp", "model");
        profile.tool_dialect = Some(dialect);
        assert_eq!(local_wire_form(Some(&profile)), WireForm::Dialect(dialect));
        // `project` reads only `parallel_tool_calls == false`, so an explicit true is the plain request.
        let mut parallel = profile.clone();
        parallel.capabilities.parallel_tool_calls = Some(true);
        assert_eq!(local_wire_form(Some(&parallel)), WireForm::Dialect(dialect));
        for (case, change) in changes {
            let mut changed = profile.clone();
            change(&mut changed);
            let form = local_wire_form(Some(&changed));
            assert_eq!(form, WireForm::UncapturedDialect, "case={case}");
            assert!(
                form.training_example(&[], &[], json!({"role":"assistant","content":"x"}))
                    .is_err(),
                "case={case}"
            );
        }
    }
}

#[test]
fn uncaptured_and_non_text_dialect_examples_are_refused() {
    let context = [json!({"role":"user","content":"task"})];
    let target = json!({"role":"assistant","content":"answer"});
    assert!(
        WireForm::UncapturedDialect
            .training_example(&context, &[], target.clone())
            .is_err()
    );
    assert_eq!(
        WireForm::UncapturedDialect.apply(&context).unwrap(),
        WireForm::SingleSystemPrefix.apply(&context).unwrap()
    );
    let structured = [
        json!({"role":"system","content":[{"type":"text","text":"policy"}]}),
        json!({"role":"user","content":"task"}),
    ];
    assert!(
        WireForm::Dialect(crate::llm::tool_dialect::ToolDialect::Qwen3)
            .training_example(&structured, &[], target)
            .is_err()
    );
}

#[test]
fn dialect_training_examples_extend_the_request_the_profile_projects() {
    use crate::llm::profiles::ModelProfile;
    use crate::llm::tool_dialect::ToolDialect;
    let context = vec![
        json!({"role":"system","content":"policy"}),
        json!({"role":"developer","content":"workspace"}),
        json!({"role":"user","content":"read a","dial_evidence":{"artifact":"a"}}),
        json!({"role":"assistant","content":null,"dial_provider_content":[{"type":"text","text":"raw"}],
            "tool_calls":[{"id":"c1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}),
        json!({"role":"tool","tool_call_id":"c1","content":"apricot"}),
    ];
    let target =
        json!({"role":"assistant","content":"the file says apricot","dial_recall":"notes"});
    let tools = [
        json!({"type":"function","function":{"name":"read","parameters":{
        "type":"object","properties":{"path":{"type":"string"}}}}}),
    ];
    for &dialect in ToolDialect::ALL {
        let mut profile = ModelProfile::minimal("llama-cpp", "model");
        profile.tool_dialect = Some(dialect);
        let form = local_wire_form(Some(&profile));
        let example = form
            .training_example(&context, &tools, target.clone())
            .unwrap();
        let req = crate::llm::Chat {
            messages: form.apply(&context).unwrap().into_owned(),
            tools: tools.to_vec(),
            temperature: 0.0,
            max_tokens: 64,
            seed: None,
        };
        let (body, _) = crate::llm::profiled_chat_body(
            "http://127.0.0.1:8080/v1",
            "model",
            &req,
            5,
            false,
            Some(&profile),
        )
        .unwrap();
        let sent = body["messages"].as_array().unwrap();
        let trained = example["messages"].as_array().unwrap();
        assert_eq!(trained.len(), sent.len() + 1, "dialect={dialect:?}");
        assert_eq!(
            &trained[..sent.len()],
            sent.as_slice(),
            "dialect={dialect:?}"
        );
        assert_eq!(example["tools"], body["tools"], "dialect={dialect:?}");
        assert_eq!(trained.last().unwrap()["role"], "assistant");
        assert!(
            trained
                .iter()
                .all(|m| m.get("dial_provider_content").is_none())
        );
    }
}

/// Only plain layouts count as a server-parser fault; every explicit dialect expects its text calls.
#[test]
fn text_lifts_signal_a_parser_fault_only_on_plain_layouts() {
    use crate::llm::tool_dialect::ToolDialect;
    assert!(WireForm::Canonical.signals_parser_fault());
    assert!(WireForm::SingleSystemPrefix.signals_parser_fault());
    assert!(!WireForm::UncapturedDialect.signals_parser_fault());
    for dialect in ToolDialect::ALL {
        assert!(
            !WireForm::Dialect(*dialect).signals_parser_fault(),
            "{dialect:?}"
        );
    }
}
