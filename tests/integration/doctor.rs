//! Offline coverage for the setup command used by Desktop's model library.
use dial::llm::fake::{self, Script};
use serde_json::json;
use std::process::Command;

#[test]
fn download_and_use_ollama_with_no_explicit_provider_url() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let server = fake::serve(vec![
        fake::json(200, &json!({"version": "test"})),
        fake::json(200, &json!({"models": []})),
        Script::Http {
            status: 200,
            content_type: "application/x-ndjson",
            body: b"{\"status\":\"success\"}\n".to_vec(),
        },
    ]);
    let config_path = home.path().join("config.toml");
    std::fs::write(
        &config_path,
        "provider = 'ollama'\nmodel = 'chat-test'\n\
         [providers.ollama]\nenabled = true\n\
         [model_roles.small]\nprovider = 'ollama'\nmodel = 'helper-test'\n\
         base_url = 'https://explicit-ollama.example/v1'\n",
    )
    .unwrap();
    let dial = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_dial"))
            .current_dir(project.path())
            .env("DIAL_HOME", home.path())
            .env("OLLAMA_BASE_URL", &server.url)
            .env("NO_PROXY", "127.0.0.1")
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "dial {args:?}: {}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr),
        );
        String::from_utf8(result.stdout).unwrap()
    };

    let output = dial(&["doctor", "--fix", "embeddings:embeddinggemma", "--yes"]);
    assert!(output.contains("Embedding model: ollama / embeddinggemma"));
    let requests = server.requests();
    let expected = ["GET /api/version ", "GET /api/tags ", "POST /api/pull "];
    assert_eq!(requests.len(), expected.len());
    for (request, prefix) in requests.iter().zip(expected) {
        assert!(fake::request_line(request).starts_with(prefix));
    }
    assert_eq!(fake::body(&requests[2])["model"], "embeddinggemma");

    let config: serde_json::Value =
        serde_json::from_str(&dial(&["config", "list", "--json"])).unwrap();
    let settings = config["settings"].as_array().unwrap();
    for (key, expected) in [
        ("model", "chat-test"),
        ("endpoint.base_url", server.url.as_str()),
        (
            "model_roles.small.base_url",
            "https://explicit-ollama.example/v1",
        ),
        ("model_roles.embedding.provider", "ollama"),
        ("model_roles.embedding.model", "embeddinggemma"),
        ("model_roles.embedding.base_url", server.url.as_str()),
    ] {
        let row = settings.iter().find(|item| item["key"] == key).unwrap();
        assert_eq!(row["value"], expected, "{key}");
    }
}
