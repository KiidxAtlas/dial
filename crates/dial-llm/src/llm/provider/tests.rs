use super::*;
use crate::llm::cancel::Patience;
use crate::llm::fake::{self, Script, header, request_line};
use serde_json::json;

mod account_failover;
mod anthropic;
mod compaction_handoff;
mod credentials;
mod dialect_frames;
mod endpoint_dispatch;
mod images;
mod llama_server;
mod local_requests;
mod local_runtime;
mod prompt_caching;
mod reasoning_silence;
mod request_profiles;
mod tool_exposure;
mod transport_retry;
mod usage_and_cost;

fn endpoint(base_url: &str) -> ProviderKind {
    ProviderKind::Endpoint {
        base_url: base_url.into(),
        model: "gpt-x".into(),
        api_key: Some("sk-secret".into()),
    }
}

fn backend(kind: ProviderKind) -> Backend {
    let mut backend = Backend::new(kind, PathBuf::from("/nonexistent/python"), 5);
    backend.retry_backoff = Duration::from_millis(1);
    backend
}

fn anthropic_endpoint(base_url: &str) -> ProviderKind {
    ProviderKind::AnthropicEndpoint {
        base_url: base_url.into(),
        model: "claude-test".into(),
        api_key: Some("anth-secret".into()),
    }
}

#[test]
fn sonnet_recovery_uses_the_exact_model_limit_unless_overridden() {
    for (model, limit) in [
        ("claude-sonnet-5-6", Some(128_000)),
        ("claude-sonnet-5-6-custom", None),
    ] {
        let mut remote = backend(ProviderKind::AnthropicEndpoint {
            base_url: "https://api.anthropic.com/v1".into(),
            model: model.into(),
            api_key: None,
        });
        assert_eq!(remote.output_budget(8192), 8192);
        assert_eq!(remote.stated_output_limit(), limit, "{model}");
        remote.metadata.max_output_tokens = Some(16_384);
        assert_eq!(remote.stated_output_limit(), Some(16_384));
    }
}

fn request() -> Chat {
    Chat {
        messages: vec![json!({"role": "user", "content": "SECRET-PROMPT"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    }
}

fn ok(text: &str) -> Script {
    fake::json(
        200,
        &json!({"choices": [{"finish_reason": "stop", "message": {"content": text}}]}),
    )
}

fn read_tool_definition() -> serde_json::Value {
    json!({"type":"function","function":{"name":"read","parameters":{"type":"object","properties":{"path":{"type":"string"},"limit":{"type":"integer"}}}}})
}

fn anthropic_sse(events: &[serde_json::Value]) -> String {
    events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect()
}

fn thinking_tool_events() -> Vec<serde_json::Value> {
    vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":7,"output_tokens":0,"cache_read_input_tokens":11,"cache_creation_input_tokens":13}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"consider "}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"the file"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed-block"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Reading "}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"now."}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"call-a","name":"read","input":{}}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"a.rs\"}"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":19}}),
        json!({"type":"message_stop"}),
    ]
}

fn notices_of(remote: &mut Backend) -> (Result<Reply>, Vec<String>) {
    let mut notices = Vec::new();
    let result = remote.chat_with_control(
        None,
        &request(),
        5,
        None,
        &mut |notice| notices.push(notice.to_owned()),
        Arc::new(AtomicBool::new(false)),
    );
    (result, notices)
}
