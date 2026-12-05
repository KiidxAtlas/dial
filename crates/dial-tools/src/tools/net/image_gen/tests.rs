use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::thread::JoinHandle;

use base64::Engine as _;
use serde_json::{Value, json};

use super::{ImageGen, Request, TOOL, Wire, auto_tools, output_extension, request_body, resolve};
use crate::config::types::{Config, EndpointConfig};
use crate::tools::integrations::ext::{Registry, Tool, ToolContext};
use crate::tools::testkit;

fn image_bytes(format: image::ImageFormat) -> Vec<u8> {
    let image = image::DynamicImage::new_rgb8(2, 2);
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}
const KEY: &str = "sk-test-key";

/// Answers exactly one HTTP request on loopback and returns the raw request text.
fn serve_once(status: u16, body: String) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let mut request = String::new();
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            request.push_str(&line);
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }
        let mut payload = vec![0u8; length];
        reader.read_exact(&mut payload).unwrap();
        request.push_str(&String::from_utf8_lossy(&payload));
        let mut stream = reader.into_inner();
        let response = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
        request
    });
    (base, handle)
}

fn ok_body(bytes: &[u8]) -> String {
    json!({"data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(bytes)}]})
        .to_string()
}

/// A user directory holding one saved key for `base`.
fn user_dir_with_key(base: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    std::fs::write(&path, json!({ base: KEY }).to_string()).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    dir
}

fn config_for(base: &str, user_dir: &std::path::Path) -> Config {
    let mut config = Config {
        user_dir: user_dir.to_path_buf(),
        ..Config::default()
    };
    config.image.base_url = base.to_owned();
    config
}

fn run(ws: &crate::tools::Workspace, config: &Config, args: Value) -> crate::tools::ToolOutput {
    let authorize = testkit::authorize_in_workspace(ws, "image_gen");
    ImageGen.call(
        &ToolContext {
            workspace: ws,
            config,
            mutation_authorizer: Some(&authorize),
            confirm: None,
        },
        &args,
    )
}

#[test]
fn writes_decoded_png_and_sends_model_prompt_and_key() {
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user_dir = user_dir_with_key(&base);
    let config = config_for(&base, user_dir.path());

    let out = run(
        &ws,
        &config,
        json!({"prompt": "a red fox", "output": "fox.png", "size": "1536x1024"}),
    );

    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("from gpt-image-1.5"), "{}", out.text);
    assert_eq!(std::fs::read(ws.root().join("fox.png")).unwrap(), png);
    let request = server.join().unwrap();
    let lower = request.to_ascii_lowercase();
    assert!(
        request.starts_with("POST /v1/images/generations "),
        "{request}"
    );
    assert!(
        lower.contains(&format!("authorization: bearer {KEY}")),
        "{request}"
    );
    let (_, payload) = request.split_once("\r\n\r\n").expect("request body");
    let body: Value = serde_json::from_str(payload).unwrap();
    assert_eq!(body["prompt"], "a red fox", "{request}");
    assert_eq!(body["size"], "1536x1024", "{request}");
    assert_eq!(body["model"], "gpt-image-1.5", "{request}");
    assert!(body.get("response_format").is_none(), "{request}");
}

#[test]
fn every_returned_image_is_written_beside_the_output_without_overwriting() {
    let (_dir, ws) = testkit::workspace();
    std::fs::create_dir(ws.root().join("art")).unwrap();
    // `fox-2.png` is taken, so the second image skips to the next free name.
    std::fs::write(ws.root().join("art/fox-2.png"), b"keep").unwrap();
    let png = image_bytes(image::ImageFormat::Png);
    let jpeg = image_bytes(image::ImageFormat::Jpeg);
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let body = json!({"data": [
        {"b64_json": encode(&png)},
        {"b64_json": encode(&jpeg)},
        {"b64_json": encode(&png)}
    ]})
    .to_string();
    let (base, server) = serve_once(200, body);
    let user_dir = user_dir_with_key(&base);
    let config = config_for(&base, user_dir.path());

    let out = run(
        &ws,
        &config,
        json!({"prompt": "a red fox", "output": "art/fox.png"}),
    );
    server.join().unwrap();

    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("Wrote 3 PNG images"), "{}", out.text);
    for name in ["art/fox.png", "art/fox-3.png", "art/fox-4.png"] {
        assert!(out.text.contains(name), "{name}: {}", out.text);
        let saved = std::fs::read(ws.root().join(name)).unwrap();
        assert_eq!(
            image::guess_format(&saved).unwrap(),
            image::ImageFormat::Png,
            "{name}"
        );
    }
    assert_eq!(
        std::fs::read(ws.root().join("art/fox-2.png")).unwrap(),
        b"keep"
    );
    assert_eq!(std::fs::read_dir(ws.root().join("art")).unwrap().count(), 4);
}

#[test]
fn an_oversized_batch_is_refused_and_writes_nothing() {
    let (_dir, ws) = testkit::workspace();
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(image_bytes(image::ImageFormat::Png));
    let body =
        json!({"data": vec![json!({"b64_json": encoded}); super::MAX_IMAGES + 1]}).to_string();
    let (base, server) = serve_once(200, body);
    let user_dir = user_dir_with_key(&base);
    let config = config_for(&base, user_dir.path());
    let out = run(
        &ws,
        &config,
        json!({"prompt": "a fox", "output": "fox.png"}),
    );
    server.join().unwrap();
    assert!(out.is_error);
    assert!(out.text.contains("at most"), "{}", out.text);
    assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 0);
}

#[test]
fn converts_native_output_to_the_requested_format() {
    for (native, output, expected) in [
        (
            image::ImageFormat::Jpeg,
            "lake.png",
            image::ImageFormat::Png,
        ),
        (
            image::ImageFormat::Png,
            "lake.jpg",
            image::ImageFormat::Jpeg,
        ),
        (
            image::ImageFormat::Png,
            "lake.webp",
            image::ImageFormat::WebP,
        ),
    ] {
        let (_dir, ws) = testkit::workspace();
        let bytes = if native == image::ImageFormat::Jpeg {
            image_bytes(native)
        } else {
            // High-bit-depth RGBA must work with JPEG and WebP's 8-bit encoders.
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(
                2,
                2,
                image::Rgba([u16::MAX, 0, 0, u16::MAX / 2]),
            ))
            .write_to(&mut bytes, native)
            .unwrap();
            bytes.into_inner()
        };
        let (base, server) = serve_once(200, ok_body(&bytes));
        let user_dir = user_dir_with_key(&base);
        let config = config_for(&base, user_dir.path());
        let out = run(&ws, &config, json!({"prompt": "a lake", "output": output}));
        server.join().unwrap();

        assert!(!out.is_error, "{output}: {}", out.text);
        let saved = std::fs::read(ws.root().join(output)).unwrap();
        assert_eq!(image::guess_format(&saved).unwrap(), expected, "{output}");
        let decoded = image::load_from_memory(&saved).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 2), "{output}");
        assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 1);
    }
}

#[test]
fn refuses_to_overwrite_existing_file_before_calling_the_api() {
    let (_dir, ws) = testkit::workspace();
    std::fs::write(ws.root().join("keep.png"), b"original").unwrap();
    let config = config_for("http://127.0.0.1:9/v1", ws.root());

    let out = run(
        &ws,
        &config,
        json!({"prompt": "a tree", "output": "keep.png"}),
    );

    assert!(out.is_error);
    assert!(out.text.contains("already exists"), "{}", out.text);
    assert_eq!(
        std::fs::read(ws.root().join("keep.png")).unwrap(),
        b"original"
    );
}

#[test]
fn rejects_output_outside_the_workspace_before_calling_the_api() {
    let (_dir, ws) = testkit::workspace();
    let config = config_for("http://127.0.0.1:9/v1", ws.root());

    let out = run(
        &ws,
        &config,
        json!({"prompt": "a tree", "output": "../escape.png"}),
    );

    assert!(out.is_error);
    assert!(!ws.root().parent().unwrap().join("escape.png").exists());
}

#[test]
fn rejects_unknown_size_and_empty_prompt_without_a_request() {
    let (_dir, ws) = testkit::workspace();
    let config = config_for("http://127.0.0.1:9/v1", ws.root());

    let bad_size = run(
        &ws,
        &config,
        json!({"prompt": "a tree", "output": "a.png", "size": "512x512"}),
    );
    assert!(bad_size.is_error);
    assert!(
        bad_size.text.contains("size must be one of"),
        "{}",
        bad_size.text
    );

    let empty = run(&ws, &config, json!({"prompt": "   ", "output": "a.png"}));
    assert!(empty.is_error);
    assert!(!ws.root().join("a.png").exists());
}

#[test]
fn reports_api_error_message_and_writes_nothing() {
    let (_dir, ws) = testkit::workspace();
    let body = json!({"error": {"message": "prompt rejected by policy"}}).to_string();
    let (base, server) = serve_once(400, body);
    let user_dir = user_dir_with_key(&base);
    let config = config_for(&base, user_dir.path());

    let out = run(&ws, &config, json!({"prompt": "x", "output": "x.png"}));

    assert!(out.is_error);
    assert!(out.text.contains("HTTP 400"), "{}", out.text);
    assert!(
        out.text.contains("prompt rejected by policy"),
        "{}",
        out.text
    );
    assert!(!ws.root().join("x.png").exists());
    server.join().unwrap();
}

#[test]
fn rejects_success_response_without_image_data() {
    let (_dir, ws) = testkit::workspace();
    let (base, server) = serve_once(200, json!({"data": [{}]}).to_string());
    let user_dir = user_dir_with_key(&base);
    let config = config_for(&base, user_dir.path());

    let out = run(&ws, &config, json!({"prompt": "x", "output": "x.png"}));

    assert!(out.is_error);
    assert!(out.text.contains("no b64_json"), "{}", out.text);
    server.join().unwrap();
}

#[test]
fn missing_key_fails_before_any_request() {
    let (_dir, ws) = testkit::workspace();
    let user_dir = tempfile::tempdir().unwrap();
    let mut config = config_for("http://127.0.0.1:9/v1", user_dir.path());
    config.image.api_key_env = Some("DIAL_IMAGE_GEN_TEST_UNSET_KEY_7F3A".into());

    let out = run(&ws, &config, json!({"prompt": "x", "output": "x.png"}));

    assert!(out.is_error);
    assert!(!ws.root().join("x.png").exists());
}

#[test]
fn always_requires_approval() {
    assert!(ImageGen.needs_approval(&json!({"prompt": "x", "output": "x.png"})));
}

const XAI_BASE: &str = "https://api.x.ai/v1";

fn xai_session(user_dir: &std::path::Path) -> Config {
    let mut config = Config {
        user_dir: user_dir.to_path_buf(),
        ..Config::default()
    };
    config.endpoint = Some(EndpointConfig {
        base_url: XAI_BASE.into(),
        api_key_env: None,
        allow_insecure: false,
        protocol: None,
        headers: None,
        account_id: None,
    });
    config
}

#[test]
fn auto_reports_missing_credentials_for_a_customized_endpoint() {
    let base = "http://127.0.0.1:9/v1";
    let keyed = user_dir_with_key(base);
    let mut config = config_for(base, keyed.path());
    assert_eq!(auto_tools(&config).unwrap().len(), 1);

    config.image.auto = false;
    assert!(auto_tools(&config).unwrap().is_empty());

    let empty = tempfile::tempdir().unwrap();
    let unkeyed = config_for(base, empty.path());
    assert!(auto_tools(&unkeyed).is_err());
}

#[test]
fn output_extension_follows_the_resolved_route_and_reports_missing_routes() {
    let base = "http://127.0.0.1:9/v1";
    let keyed = user_dir_with_key(base);
    assert_eq!(
        output_extension(&config_for(base, keyed.path())).unwrap(),
        "png"
    );

    let xai = user_dir_with_key(XAI_BASE);
    assert_eq!(output_extension(&xai_session(xai.path())).unwrap(), "jpg");

    let empty = tempfile::tempdir().unwrap();
    assert!(output_extension(&config_for(base, empty.path())).is_err());
}

#[test]
fn registry_offers_image_gen_without_an_integrations_entry_when_keyed() {
    let base = "http://127.0.0.1:9/v1";
    let dir = tempfile::tempdir().unwrap();
    let user_dir = user_dir_with_key(base);
    let mut config = Config {
        project_root: dir.path().to_path_buf(),
        user_dir: user_dir.path().to_path_buf(),
        state_dir: dir.path().join("state"),
        integrations: Vec::new(),
        ..Config::default()
    };
    config.image.base_url = base.into();
    assert!(Registry::standard(&config, Vec::new()).contains("image_gen"));

    config.image.auto = false;
    assert!(!Registry::standard(&config, Vec::new()).contains("image_gen"));
}

#[test]
fn opus_without_an_image_role_keeps_the_automatic_tool_available() {
    use crate::llm::model_config::{ModelSelection, ProviderSpec};
    let (_dir, ws) = testkit::workspace();
    let user = tempfile::tempdir().unwrap();
    let mut config = Config {
        project_root: ws.root().into(),
        state_dir: ws.root().join("state"),
        user_dir: user.path().into(),
        integrations: Vec::new(),
        ..Default::default()
    }
    .with_selection(&ModelSelection::new("anthropic", "claude-opus-4-6"));
    // Make this independent of developer/CI provider credentials.
    for provider in ["openai", "xai"] {
        config.providers.insert(
            provider.into(),
            ProviderSpec {
                enabled: false,
                ..Default::default()
            },
        );
    }
    assert!(config.role_selection("image").is_none());
    assert!(config.model_profiles.is_empty());
    assert!(resolve(&config).is_err());
    let offered = auto_tools(&config).unwrap();
    assert_eq!(offered.len(), 1, "route setup must not hide image_gen");
    assert!(offered[0].needs_approval(&json!({"prompt":"dog", "output":"dog.png"})));
    let mut registry = Registry::standard(&config, Vec::new());
    assert!(registry.contains(TOOL));
    assert!(!registry.sync_image_generation(&config).unwrap());

    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    assert!(
        out.is_error,
        "offering a tool must not invent an image service"
    );
    assert!(!ws.root().join("dog.png").exists());

    config.image.auto = false;
    assert!(registry.sync_image_generation(&config).unwrap());
    assert!(!registry.contains(TOOL), "explicit opt-out still wins");
}

#[test]
fn opus_without_an_image_role_reuses_the_saved_openai_image_key() {
    use crate::llm::model_config::ModelSelection;
    let user = user_dir_with_key("https://api.openai.com/v1");
    let config = Config {
        user_dir: user.path().into(),
        integrations: Vec::new(),
        ..Default::default()
    }
    .with_selection(&ModelSelection::new("anthropic", "claude-opus-4-6"));
    assert!(config.role_selection("image").is_none());
    assert!(config.model_profiles.is_empty());
    assert_eq!(auto_tools(&config).unwrap().len(), 1);
    let target = resolve(&config).unwrap();
    assert_eq!(target.base_url, "https://api.openai.com/v1");
    assert_eq!(
        target.model,
        crate::config::image::ImageConfig::default().model
    );
    assert_eq!(target.key, KEY);
    assert_eq!(config.provider.as_deref(), Some("anthropic"));
    assert_eq!(config.model, "claude-opus-4-6");
}

#[test]
fn image_capable_session_provider_supplies_endpoint_model_and_key() {
    let user_dir = user_dir_with_key(XAI_BASE);
    let config = xai_session(user_dir.path());

    let target = resolve(&config).unwrap();
    assert_eq!(target.base_url, XAI_BASE);
    assert_eq!(target.model, "grok-imagine-image-2.0");
    assert_eq!(target.wire, Wire::Xai);
    assert_eq!(target.key, KEY);
    assert_eq!(auto_tools(&config).unwrap().len(), 1);

    let body = request_body(
        &target,
        &Request {
            animation: None,
            prompt: "a fox",
            size: "1536x1024",
            output: "fox.png",
            source: None,
        },
    );
    assert_eq!(body["aspect_ratio"], "3:2");
    assert_eq!(body["response_format"], "b64_json");
    assert!(body.get("size").is_none(), "{body}");
}

#[test]
fn customized_image_settings_win_over_the_session_provider() {
    let base = "http://127.0.0.1:9/v1";
    let user_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        user_dir.path().join("credentials.json"),
        json!({ base: KEY, XAI_BASE: "xai-key" }).to_string(),
    )
    .unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(
        user_dir.path().join("credentials.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let mut config = xai_session(user_dir.path());
    config.image.base_url = base.into();

    let target = resolve(&config).unwrap();
    assert_eq!(target.base_url, base);
    assert_eq!(target.model, "gpt-image-1.5");
    assert_eq!(target.wire, Wire::OpenAi);
    assert_eq!(target.key, KEY);
}

#[test]
fn explicit_image_credentials_prevent_session_inheritance() {
    let base = "https://api.openai.com/v1";
    let user_dir = user_dir_with_key(base);
    std::fs::write(
        user_dir.path().join("credentials.json"),
        json!({base: KEY, XAI_BASE: "session-key"}).to_string(),
    )
    .unwrap();
    let mut config = xai_session(user_dir.path());
    config.image.api_key_env = Some("DIAL_IMAGE_GEN_TEST_UNSET_KEY_7F3A".into());
    let target = resolve(&config).unwrap();
    assert_eq!(target.base_url, base);
    assert_eq!(target.key, KEY);
}

#[test]
fn rejects_invalid_destinations_before_network() {
    let (_dir, ws) = testkit::workspace();
    let user_dir = user_dir_with_key("http://127.0.0.1:9/v1");
    let config = config_for("http://127.0.0.1:9/v1", user_dir.path());
    for (output, diagnostic) in [("dog.txt", "extension"), ("missing/dog.png", "destination")] {
        let out = run(&ws, &config, json!({"prompt": "dog", "output": output}));
        assert!(out.is_error);
        assert!(out.text.contains(diagnostic), "{}", out.text);
        assert!(!ws.root().join(output).exists());
    }
    assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 0);
}

#[test]
fn rejects_corrupt_images_without_leaving_files() {
    for bytes in [
        b"\x89PNG\r\n\x1a\n\x01\x02\x03\x04".as_slice(),
        b"\xff\xd8\xff\xe0\x09\x09\x09".as_slice(),
    ] {
        let (_dir, ws) = testkit::workspace();
        let (base, server) = serve_once(200, ok_body(bytes));
        let user_dir = user_dir_with_key(&base);
        let config = config_for(&base, user_dir.path());
        let out = run(&ws, &config, json!({"prompt": "dog", "output": "dog.png"}));
        server.join().unwrap();
        assert!(out.is_error, "{}", out.text);
        assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 0);
    }
}

#[test]
fn verifies_image_role_through_generation_with_expected_dimensions() {
    use crate::config::paths::Layout;
    use crate::llm::catalog::{
        ModelEntry,
        readiness::{ReadinessState, Role, VerifyContext},
    };
    use crate::llm::model_config::ModelSelection;
    use crate::llm::profiles::ImageGenerationApi;

    let png = |pixels| {
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(pixels, pixels)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        encoded.into_inner()
    };
    for (bytes, expect_ready) in [
        (png(1024), true),
        (png(2), false),
        (b"\x89PNG\r\n\x1a\n\x01\x02\x03\x04".to_vec(), false),
    ] {
        let (base, server) = serve_once(200, ok_body(&bytes));
        let user_dir = user_dir_with_key(&base);
        let mut config = config_for(&base, user_dir.path());
        config.image.model = "dall-e-3".into();
        config.image.api = Some(ImageGenerationApi::Images);
        config.image.timeout_secs = 3;
        let layout = Layout {
            user_dir: user_dir.path().to_path_buf(),
            project_root: user_dir.path().to_path_buf(),
            project_dir: user_dir.path().to_path_buf(),
            state_dir: user_dir.path().to_path_buf(),
        };
        let entry = ModelEntry {
            selection: ModelSelection {
                base_url: Some(base),
                ..ModelSelection::new("fixture", "dall-e-3")
            },
            label: "fixture".into(),
            source: "fixture".into(),
            available: true,
            metadata: Default::default(),
        };
        let preflight = super::image_role_readiness(&config, &entry);
        assert_eq!(preflight.state, ReadinessState::Unverified);
        let readiness = super::verify_image_role(&VerifyContext {
            role: Role::Image,
            entry: &entry,
            config: &config,
            layout: &layout,
            cancel: Default::default(),
        });
        assert_eq!(
            readiness.state == ReadinessState::Ready,
            expect_ready,
            "{readiness:?}"
        );
        let capabilities = readiness.capabilities.unwrap();
        assert_eq!(capabilities.text_to_image, expect_ready.then_some(true));
        assert_eq!(capabilities.image_edit, Some(false));
        if !expect_ready {
            assert_eq!(
                readiness.reason_code.as_deref(),
                Some("image_response_invalid")
            );
        }
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/images/generations "));
        assert!(!user_dir.path().join("verification.png").exists());
    }
}

#[test]
fn vision_input_does_not_authorize_an_image_probe() {
    use crate::llm::catalog::{ModelEntry, readiness::ReadinessState};
    use crate::llm::model_config::ModelSelection;
    let config = Config::default();
    let entry = ModelEntry {
        selection: ModelSelection::new("fixture", "vision-only"),
        label: "vision-only".into(),
        source: "fixture".into(),
        available: true,
        metadata: crate::llm::catalog::ModelMetadata {
            vision: Some(true),
            ..Default::default()
        },
    };
    let readiness = super::image_role_readiness(&config, &entry);
    assert_eq!(readiness.state, ReadinessState::Unverified);
    assert_eq!(
        readiness.reason_code.as_deref(),
        Some("image_output_route_missing")
    );
}

#[test]
fn registry_explains_why_auto_registration_failed() {
    let (_dir, ws) = testkit::workspace();
    let user_dir = tempfile::tempdir().unwrap();
    let mut config = config_for("http://127.0.0.1:9/v1", user_dir.path());
    config.project_root = ws.root().to_path_buf();
    config.state_dir = ws.root().join("state");
    config.integrations.clear();
    let mut registry = Registry::standard(&config, Vec::new());
    assert!(!registry.contains("image_gen"));
    assert!(
        registry
            .take_notices()
            .iter()
            .any(|notice| notice.contains("image_gen"))
    );
}

#[test]
fn writes_valid_images_in_each_supported_format() {
    for (format, output) in [
        (image::ImageFormat::Png, "dog.png"),
        (image::ImageFormat::Jpeg, "dog.jpg"),
        (image::ImageFormat::WebP, "dog.webp"),
    ] {
        let (_dir, ws) = testkit::workspace();
        let bytes = image_bytes(format);
        let (base, server) = serve_once(200, ok_body(&bytes));
        let user_dir = user_dir_with_key(&base);
        let config = config_for(&base, user_dir.path());
        let out = run(&ws, &config, json!({"prompt": "dog", "output": output}));
        server.join().unwrap();
        assert!(!out.is_error, "{}", out.text);
        let saved = std::fs::read(ws.root().join(output)).unwrap();
        assert_eq!(saved, bytes);
        assert!(image::load_from_memory(&saved).is_ok());
        assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 1);
    }
}

#[test]
fn rejects_images_exceeding_decode_limits() {
    let (_dir, ws) = testkit::workspace();
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(16_385, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let (base, server) = serve_once(200, ok_body(bytes.get_ref()));
    let user_dir = user_dir_with_key(&base);
    let config = config_for(&base, user_dir.path());
    let out = run(&ws, &config, json!({"prompt": "dog", "output": "dog.png"}));
    server.join().unwrap();
    assert!(out.is_error, "{}", out.text);
    assert!(out.text.contains("decoding"), "{}", out.text);
    assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 0);
}

fn selected_config(
    base: &str,
    dir: &std::path::Path,
    api: crate::llm::profiles::ImageGenerationApi,
) -> Config {
    let mut config = xai_session(dir);
    config.endpoint.as_mut().unwrap().base_url = base.into();
    config.endpoint.as_mut().unwrap().protocol =
        Some(crate::llm::model_config::ApiProtocol::ChatCompletions);
    config.model = "selected-image-model".into();
    let selection = config.selection();
    let mut profile =
        crate::llm::profiles::ModelProfile::minimal(&selection.provider, &selection.model);
    profile.capabilities.image_generation = Some(api);
    config.model_profiles.insert("selected".into(), profile);
    config.model_profile = Some("selected".into());
    config
}

#[test]
fn selected_image_model_uses_its_own_model_and_endpoint() {
    use crate::llm::profiles::ImageGenerationApi;
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user = user_dir_with_key(&base);
    let config = selected_config(&base, user.path(), ImageGenerationApi::Images);
    assert_eq!(auto_tools(&config).unwrap().len(), 1);
    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(std::fs::read(ws.root().join("dog.png")).unwrap(), png);
    let request = server.join().unwrap();
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["model"], "selected-image-model");
}

#[test]
fn selected_chat_model_writes_inline_image_without_fetching_urls() {
    use crate::llm::profiles::ImageGenerationApi;
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png);
    let body = json!({"choices":[{"finish_reason":"stop", "message":{"images":[{"image_url":{"url":format!("data:image/png;base64,{encoded}")}}]}}]}).to_string();
    let (base, server) = serve_once(200, body);
    let user = user_dir_with_key(&base);
    let config = selected_config(&base, user.path(), ImageGenerationApi::ChatCompletions);
    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(std::fs::read(ws.root().join("dog.png")).unwrap(), png);
    let request = server.join().unwrap();
    assert!(
        request.starts_with("POST /v1/chat/completions "),
        "{request}"
    );
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["model"], "selected-image-model");
    assert_eq!(body["modalities"], json!(["image", "text"]));
    assert!(super::selected::chat_image(&json!({"choices":[{"finish_reason":"stop", "message":{"images":[{"image_url":{"url":"https://example.com/dog.png"}}]}}]})).is_err());
}

#[test]
fn image_overrides_win_and_vision_alone_does_not_select_the_chat_model() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key(XAI_BASE);
    let mut config = selected_config(XAI_BASE, user.path(), ImageGenerationApi::Responses);
    assert_eq!(resolve(&config).unwrap().model, "selected-image-model");
    config
        .model_profiles
        .get_mut("selected")
        .unwrap()
        .capabilities
        .image_generation = None;
    config
        .model_profiles
        .get_mut("selected")
        .unwrap()
        .capabilities
        .vision = Some(true);
    assert_eq!(resolve(&config).unwrap().model, "grok-imagine-image-2.0");
    config
        .model_profiles
        .get_mut("selected")
        .unwrap()
        .capabilities
        .image_generation = Some(ImageGenerationApi::Responses);
    config.image.model = "explicit-image-model".into();
    config.image.base_url = XAI_BASE.into();
    assert_eq!(resolve(&config).unwrap().model, "explicit-image-model");
}

#[test]
fn selected_model_switch_is_resolved_for_each_generation() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key(XAI_BASE);
    let mut config = selected_config(XAI_BASE, user.path(), ImageGenerationApi::Responses);
    assert_eq!(resolve(&config).unwrap().model, "selected-image-model");
    config.model = "different-model".into();
    assert_eq!(resolve(&config).unwrap().model, "grok-imagine-image-2.0");
}

#[test]
fn responses_body_selects_the_user_model_and_forces_image_generation() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key(XAI_BASE);
    let config = selected_config(XAI_BASE, user.path(), ImageGenerationApi::Responses);
    let target = resolve(&config).unwrap();
    let body = request_body(
        &target,
        &Request {
            animation: None,
            prompt: "dog",
            size: "1024x1536",
            output: "dog.png",
            source: None,
        },
    );
    assert_eq!(body["model"], "selected-image-model");
    assert_eq!(body["tools"][0]["type"], "image_generation");
    assert_eq!(body["tools"][0]["size"], "1024x1536");
    assert_eq!(body["tool_choice"]["type"], "image_generation");
    assert_eq!(body["store"], false);
}

#[test]
fn hosted_image_format_matches_destination_before_spending_quota() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key(XAI_BASE);
    let config = selected_config(XAI_BASE, user.path(), ImageGenerationApi::Responses);
    let target = resolve(&config).unwrap();
    for (output, format) in [
        ("dog.png", "png"),
        ("dog.jpg", "jpeg"),
        ("dog.jpeg", "jpeg"),
        ("dog.webp", "webp"),
    ] {
        let body = request_body(
            &target,
            &Request {
                animation: None,
                prompt: "dog",
                output,
                size: "auto",
                source: None,
            },
        );
        assert_eq!(body["tools"][0]["output_format"], format);
    }
}

#[test]
fn registry_refreshes_image_availability_after_model_switches() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key("http://127.0.0.1:9/v1");
    let mut config = selected_config(
        "http://127.0.0.1:9/v1",
        user.path(),
        ImageGenerationApi::Responses,
    );
    let mut registry = crate::tools::integrations::ext::Registry::default();
    assert!(registry.sync_image_generation(&config).unwrap());
    assert!(registry.contains(TOOL));
    assert!(!registry.sync_image_generation(&config).unwrap());
    config.model = "vision-only".into();
    config.image.api_key_env = Some("DIAL_IMAGE_GEN_TEST_UNSET_KEY_7F3A".into());
    config.image.auto = false;
    assert!(registry.sync_image_generation(&config).unwrap());
    assert!(!registry.contains(TOOL));
    config.integrations.push(TOOL.into());
    assert!(registry.sync_image_generation(&config).unwrap());
    assert!(registry.contains(TOOL));
}

#[test]
fn selected_responses_transport_publishes_only_terminal_success() {
    use crate::llm::{
        fake::{self, Script},
        profiles::ImageGenerationApi,
    };
    let png = image_bytes(image::ImageFormat::Png);
    let image = json!({"type":"image_generation_call", "status":"completed", "result":base64::engine::general_purpose::STANDARD.encode(&png)});
    for success in [true, false] {
        let (_dir, ws) = testkit::workspace();
        let terminal = if success {
            json!({"type":"response.completed","response":{"status":"completed","output":[image.clone()]}})
        } else {
            json!({"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[image.clone()]}})
        };
        let server = fake::serve(vec![Script::Sse(format!("data: {terminal}\n\n"))]);
        let user = user_dir_with_key(&server.url);
        let config = selected_config(&server.url, user.path(), ImageGenerationApi::Responses);
        let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
        assert_eq!(!out.is_error, success, "{}", out.text);
        if success {
            assert_eq!(std::fs::read(ws.root().join("dog.png")).unwrap(), png);
        } else {
            assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 0);
        }
        let requests = server.requests();
        assert_eq!(requests.len(), 1, "no retry or billing fallback");
        let request = String::from_utf8(requests[0].clone()).unwrap();
        assert!(request.starts_with("POST /v1/responses "), "{request}");
        let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["model"], "selected-image-model");
    }
}

#[test]
fn selected_image_header_values_are_not_exposed_by_provider_errors() {
    use crate::llm::{
        model_config::{HeaderValue, RequestHeader},
        profiles::ImageGenerationApi,
    };
    let (_dir, ws) = testkit::workspace();
    let (base, server) = serve_once(
        400,
        json!({"error":{"message":"echoed-custom-header-value"}}).to_string(),
    );
    let user = user_dir_with_key(&base);
    let mut config = selected_config(&base, user.path(), ImageGenerationApi::Images);
    config.endpoint.as_mut().unwrap().headers = Some(vec![RequestHeader {
        name: "x-image-routing".into(),
        value: HeaderValue::Literal("echoed-custom-header-value".into()),
    }]);
    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    assert!(out.is_error);
    assert!(
        !out.text.contains("echoed-custom-header-value"),
        "{}",
        out.text
    );
    assert!(
        server
            .join()
            .unwrap()
            .contains("echoed-custom-header-value")
    );
    assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 0);
}

#[test]
fn assigned_image_role_uses_its_model_not_main() {
    use crate::llm::{
        model_config::ModelSelection,
        profiles::{ImageGenerationApi, ModelCapabilities, ModelProfile},
    };
    let base = "https://images.example/v1";
    let user = user_dir_with_key(base);
    let mut config = Config {
        user_dir: user.path().into(),
        model: "main-chat".into(),
        ..Default::default()
    };
    config.model_roles.insert(
        "image".into(),
        ModelSelection {
            provider: "image-provider".into(),
            model: "image-model".into(),
            base_url: Some(base.into()),
            ..Default::default()
        },
    );
    config.model_profiles.insert(
        "images".into(),
        ModelProfile {
            provider: "image-provider".into(),
            model: "image-model".into(),
            capabilities: ModelCapabilities {
                image_generation: Some(ImageGenerationApi::Images),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let target = resolve(&config).unwrap();
    assert_eq!(target.model, "image-model");
    assert_eq!(target.base_url, base);
    assert_eq!(config.model, "main-chat");
}

#[test]
fn assigned_unsupported_image_model_never_falls_back_to_billed_provider() {
    let user = user_dir_with_key("https://api.openai.com/v1");
    let mut config = Config {
        user_dir: user.path().into(),
        ..Default::default()
    };
    config.model_roles.insert(
        "image".into(),
        crate::llm::model_config::ModelSelection::new("mlx", "not-an-image"),
    );
    let error = resolve(&config).err().unwrap().to_string();
    assert!(error.contains("assigned image model"), "{error}");
}

#[test]
fn native_mlx_serve_generates_png_without_a_key() {
    use crate::llm::profiles::ImageGenerationApi;
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user = tempfile::tempdir().unwrap();
    let config = selected_config(&base, user.path(), ImageGenerationApi::MlxServe);
    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    let request = server.join().unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert!(!request.to_ascii_lowercase().contains("authorization:"));
    assert!(request.starts_with("POST /v1/images/generations "));
    assert_eq!(std::fs::read(ws.root().join("dog.png")).unwrap(), png);
}

#[test]
fn native_mlx_serve_can_save_non_png_output() {
    use crate::llm::profiles::ImageGenerationApi;
    let (_dir, ws) = testkit::workspace();
    let (base, server) = serve_once(200, ok_body(&image_bytes(image::ImageFormat::Png)));
    let user = tempfile::tempdir().unwrap();
    let config = selected_config(&base, user.path(), ImageGenerationApi::MlxServe);
    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.webp"}));
    assert!(!out.is_error, "{}", out.text);
    server.join().unwrap();
    let saved = std::fs::read(ws.root().join("dog.webp")).unwrap();
    assert_eq!(
        image::guess_format(&saved).unwrap(),
        image::ImageFormat::WebP
    );
    assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 1);
}

/// The Images picker assigns a served MLX-Serve image model to the image role without writing a
/// model profile; generation must find its transport in the saved listing and call that server.
#[test]
fn image_role_assigned_from_a_served_listing_generates_through_mlx_serve() {
    use crate::llm::{
        catalog::{ModelEntry, ModelKind, ModelMetadata},
        model_config::ModelSelection,
        profiles::ImageGenerationApi,
    };
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user = tempfile::tempdir().unwrap();
    let selection = ModelSelection {
        provider: "mlx-serve".into(),
        model: "mlx-community/flux2-klein-9b-4bit".into(),
        base_url: Some(base.clone()),
        ..Default::default()
    };
    let listing = std::collections::BTreeMap::from([(
        "mlx-serve".to_owned(),
        vec![ModelEntry {
            selection: selection.clone(),
            label: selection.model.clone(),
            source: "MLX-Serve".into(),
            available: true,
            metadata: ModelMetadata {
                kind: ModelKind::Image,
                image_generation: Some(ImageGenerationApi::MlxServe),
                ..Default::default()
            },
        }],
    )]);
    crate::config::settings_store::write_private(
        &crate::config::paths::model_catalog_file(user.path()),
        &serde_json::to_vec(&listing).unwrap(),
    )
    .unwrap();
    let mut config = Config {
        user_dir: user.path().into(),
        model: "local-chat".into(),
        ..Default::default()
    };
    config.model_roles.insert("image".into(), selection);
    assert!(
        config.model_profiles.is_empty(),
        "no profile declares the transport"
    );

    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    assert!(!out.is_error, "{}", out.text);
    let request = server.join().unwrap();
    assert!(
        request.starts_with("POST /v1/images/generations "),
        "{request}"
    );
    assert!(
        request.contains("mlx-community/flux2-klein-9b-4bit"),
        "{request}"
    );
    assert_eq!(std::fs::read(ws.root().join("dog.png")).unwrap(), png);
}

fn chatgpt_session(user_dir: &std::path::Path) -> Config {
    use crate::llm::{chatgpt, model_config::ModelSelection};
    let config = Config {
        user_dir: user_dir.into(),
        ..Default::default()
    };
    config.with_selection(&ModelSelection::new(chatgpt::PROVIDER, "chat-model"))
}

#[test]
fn chatgpt_unknown_metadata_offers_hosted_images_without_an_api_key() {
    use crate::llm::{chatgpt, profiles::ImageGenerationApi};
    let user = tempfile::tempdir().unwrap();
    chatgpt::test_account(user.path(), false);
    let mut config = chatgpt_session(user.path());
    assert_eq!(auto_tools(&config).unwrap().len(), 1);
    let target = resolve(&config).unwrap();
    assert_eq!(target.model, "chat-model");
    assert_eq!(target.base_url, chatgpt::BASE_URL);
    assert_eq!(target.wire, Wire::Responses);
    assert_eq!(target.account_id.as_deref(), Some("oaiapp_test"));
    assert!(target.key.is_empty());
    use crate::tools::surface::catalog::Readiness;
    assert!(matches!(
        ImageGen.readiness(&config),
        Readiness::ApprovalRequired { .. }
    ));

    let mut profile = crate::llm::profiles::ModelProfile::minimal(chatgpt::PROVIDER, "chat-model");
    profile.capabilities.image_generation = Some(ImageGenerationApi::Disabled);
    config.model_profiles.insert("disabled".into(), profile);
    config
        .model_roles
        .insert("image".into(), config.selection());
    assert!(
        auto_tools(&config).is_err(),
        "explicitly disabled image roles must not fall back"
    );
    assert!(
        matches!(
            ImageGen.readiness(&config),
            Readiness::MissingPrerequisite { ref reason } if reason.starts_with("no usable image route")
        ),
        "{:?}",
        ImageGen.readiness(&config)
    );
}

#[test]
fn chatgpt_image_role_generates_through_the_subscription_while_main_uses_another_provider() {
    use crate::llm::{chatgpt, model_config::ModelSelection};
    let user = tempfile::tempdir().unwrap();
    chatgpt::test_account(user.path(), false);
    let mut config = Config {
        user_dir: user.path().into(),
        model: "text-only".into(),
        ..Default::default()
    };
    assert_ne!(config.selection().provider, chatgpt::PROVIDER);
    config.model_roles.insert(
        "image".into(),
        ModelSelection::new(chatgpt::PROVIDER, "chat-model"),
    );
    assert_eq!(auto_tools(&config).unwrap().len(), 1);
    let target = resolve(&config).unwrap();
    assert_eq!(target.model, "chat-model");
    assert_eq!(target.base_url, chatgpt::BASE_URL);
    assert_eq!(target.wire, Wire::Responses);
    assert_eq!(target.account_id.as_deref(), Some("oaiapp_test"));
    assert!(target.key.is_empty());
    assert_eq!(config.model, "text-only");
}

#[test]
fn any_chat_model_can_automatically_use_a_configured_image_profile() {
    use crate::llm::profiles::{ImageGenerationApi, ModelProfile};
    let user = tempfile::tempdir().unwrap();
    let mut config = Config {
        user_dir: user.path().into(),
        model: "text-only".into(),
        ..Default::default()
    };
    let base = "http://127.0.0.1:9/v1";
    config.providers.insert(
        "pictures".into(),
        crate::llm::model_config::ProviderSpec {
            base_url: base.into(),
            ..Default::default()
        },
    );
    let mut profile = ModelProfile::minimal("pictures", "image-model");
    profile.capabilities.image_generation = Some(ImageGenerationApi::Images);
    config.model_profiles.insert("pictures".into(), profile);
    assert_eq!(auto_tools(&config).unwrap().len(), 1);
    let target = resolve(&config).unwrap();
    assert_eq!(target.model, "image-model");
    assert_eq!(target.base_url, base);
    assert_eq!(config.model, "text-only");

    config.providers.get_mut("pictures").unwrap().enabled = false;
    assert!(
        resolve(&config).is_err(),
        "disabled providers are not image candidates"
    );
}

#[test]
fn assigned_image_errors_are_reported_even_with_default_image_settings() {
    let user = tempfile::tempdir().unwrap();
    let mut config = Config {
        user_dir: user.path().into(),
        ..Default::default()
    };
    config.model_roles.insert(
        "image".into(),
        crate::llm::model_config::ModelSelection::new("mlx", "unsupported"),
    );
    assert!(auto_tools(&config).is_err());
}

#[test]
fn shared_image_profile_generates_without_changing_main() {
    use crate::llm::{
        model_config::ProviderSpec,
        profiles::{ImageGenerationApi, ModelProfile},
    };
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user = user_dir_with_key(&base);
    let mut config = Config {
        user_dir: user.path().into(),
        model: "text-only".into(),
        ..Default::default()
    };
    config.providers.insert(
        "pictures".into(),
        ProviderSpec {
            base_url: base,
            ..Default::default()
        },
    );
    let mut profile = ModelProfile::minimal("pictures", "image-model");
    profile.capabilities.image_generation = Some(ImageGenerationApi::Images);
    config.model_profiles.insert("pictures".into(), profile);
    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(std::fs::read(ws.root().join("dog.png")).unwrap(), png);
    let request = server.join().unwrap();
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["model"], "image-model");
    assert_eq!(config.model, "text-only");
}

#[test]
fn chatgpt_hosted_images_enforce_account_endpoint_and_auth_policy() {
    use crate::llm::{
        chatgpt,
        model_config::{AuthMethod, ProviderSpec},
    };
    let user = tempfile::tempdir().unwrap();
    let mut config = chatgpt_session(user.path());
    assert!(
        super::selected::resolve(&config).is_err(),
        "sign-in required"
    );
    chatgpt::test_account(user.path(), false);
    config.chatgpt_allowed_accounts = Some(["other-account".into()].into());
    assert!(
        super::selected::resolve(&config).is_err(),
        "private account policy enforced"
    );
    config.chatgpt_allowed_accounts = None;
    config.endpoint.as_mut().unwrap().base_url = "https://untrusted.example".into();
    assert!(
        super::selected::resolve(&config).is_err(),
        "OAuth route requires official endpoint"
    );
    config.endpoint.as_mut().unwrap().base_url = chatgpt::BASE_URL.into();
    config.providers.insert(
        chatgpt::PROVIDER.into(),
        ProviderSpec {
            auth: AuthMethod::ApiKey,
            ..Default::default()
        },
    );
    assert!(
        super::selected::resolve(&config).unwrap().is_none(),
        "API-key selection forbids OAuth"
    );
}

#[test]
fn configured_chatgpt_route_is_shared_with_local_main() {
    use crate::llm::{chatgpt, profiles::ModelProfile};
    let user = tempfile::tempdir().unwrap();
    chatgpt::test_account(user.path(), false);
    let mut config = Config {
        user_dir: user.path().into(),
        model: "local-text".into(),
        ..Default::default()
    };
    config.model_profiles.insert(
        "chatgpt".into(),
        ModelProfile::minimal(chatgpt::PROVIDER, "chat-model"),
    );
    let target = resolve(&config).unwrap();
    assert_eq!(target.model, "chat-model");
    assert_eq!(target.wire, Wire::Responses);
    assert_eq!(target.account_id.as_deref(), Some("oaiapp_test"));
    let mut registry = Registry::default();
    assert!(registry.sync_image_generation(&config).unwrap());
    assert!(registry.contains(TOOL));
    config.model = "another-text-model".into();
    assert!(!registry.sync_image_generation(&config).unwrap());
    assert!(registry.contains(TOOL));
}

#[test]
fn chatgpt_hosted_tool_refusal_is_recognised() {
    use super::selected::refuses_hosted_tool;
    let refusal = anyhow::anyhow!(
        "model server returned HTTP 400: Tool choice 'image_generation' not found in 'tools' parameter."
    )
    .context("requesting image generation");
    assert!(refuses_hosted_tool(&refusal));
    for other in [
        "model server returned HTTP 400: Invalid size",
        "model server returned HTTP 429: rate limited",
        "model server returned HTTP 500: Tool choice 'image_generation' not found",
    ] {
        assert!(!refuses_hosted_tool(&anyhow::anyhow!("{other}")), "{other}");
    }
}

#[test]
fn chatgpt_account_that_refused_hosted_images_withdraws_image_gen() {
    use crate::llm::chatgpt;
    let user = tempfile::tempdir().unwrap();
    chatgpt::test_account(user.path(), false);
    let config = chatgpt_session(user.path());
    let mut registry = Registry::default();
    assert!(registry.sync_image_generation(&config).unwrap());
    assert!(registry.contains(TOOL));

    let dir = crate::config::paths::subscription_auth_dir(user.path()).unwrap();
    super::selected::record_refusal(&dir, "oaiapp_test");

    let error = resolve(&config)
        .err()
        .expect("refused account no longer resolves");
    assert!(
        error.is::<super::selected::HostedImageRefused>(),
        "{error:#}"
    );
    assert!(format!("{error:#}").contains("/models"), "{error:#}");
    assert!(auto_tools(&config).unwrap().is_empty());
    assert!(registry.sync_image_generation(&config).unwrap());
    assert!(!registry.contains(TOOL), "withdrawn after the refusal");

    // Another sign-in is unaffected.
    let other = tempfile::tempdir().unwrap();
    chatgpt::test_account(other.path(), false);
    assert_eq!(auto_tools(&chatgpt_session(other.path())).unwrap().len(), 1);
}

#[test]
fn keyed_xai_image_default_is_shared_with_other_chat_providers() {
    use crate::llm::model_config::{AuthMethod, ProviderSpec};
    let user = user_dir_with_key(XAI_BASE);
    let mut config = Config {
        user_dir: user.path().into(),
        model: "text-only".into(),
        ..Default::default()
    };
    config.providers.insert(
        "openai".into(),
        ProviderSpec {
            enabled: false,
            ..Default::default()
        },
    );
    let target = resolve(&config).unwrap();
    assert_eq!(target.base_url, XAI_BASE);
    assert_eq!(target.model, "grok-imagine-image-2.0");
    config.providers.insert(
        "xai".into(),
        ProviderSpec {
            auth: AuthMethod::OAuth,
            ..Default::default()
        },
    );
    assert!(
        resolve(&config).is_err(),
        "do not bypass explicit authentication selection"
    );
}

#[test]
fn unavailable_automatic_main_does_not_block_a_shared_route_but_assigned_role_does() {
    use crate::llm::{
        model_config::ProviderSpec,
        profiles::{ImageGenerationApi, ModelProfile},
    };
    let user = tempfile::tempdir().unwrap();
    // No signed-in ChatGPT account: the automatic main candidate is unavailable.
    let mut config = chatgpt_session(user.path());
    config.providers.insert(
        "pictures".into(),
        ProviderSpec {
            base_url: "http://127.0.0.1:9/v1".into(),
            ..Default::default()
        },
    );
    let mut profile = ModelProfile::minimal("pictures", "image-model");
    profile.capabilities.image_generation = Some(ImageGenerationApi::Images);
    config.model_profiles.insert("pictures".into(), profile);
    assert_eq!(resolve(&config).unwrap().model, "image-model");
    config
        .model_roles
        .insert("image".into(), config.selection());
    assert!(
        resolve(&config).is_err(),
        "assigned route must not switch provider"
    );
    assert!(
        auto_tools(&config).is_err(),
        "assigned route errors remain visible"
    );
}

#[test]
fn automatic_chatgpt_profile_preserves_the_sessions_pinned_account() {
    use crate::llm::{chatgpt, profiles::ModelProfile};
    let user = tempfile::tempdir().unwrap();
    chatgpt::test_account(user.path(), false);
    let mut config = chatgpt_session(user.path());
    config.endpoint.as_mut().unwrap().account_id = Some("missing-pinned-account".into());
    config.model_profiles.insert(
        "chatgpt".into(),
        ModelProfile::minimal(chatgpt::PROVIDER, "other-model"),
    );
    assert!(
        super::configured_target(&config).is_none(),
        "must not switch to the globally active account"
    );
}

fn image_settings(model: &str) -> crate::config::image::ImageModelSettings {
    use crate::config::image::{ImageLora, ImageModelSettings};
    ImageModelSettings {
        model: model.into(),
        size: Some("1024x1536".into()),
        steps: Some(8),
        seed: Some(42),
        loras: vec![
            ImageLora {
                path: "/loras/style.safetensors".into(),
                scale: 1.5,
            },
            ImageLora {
                path: "detail.safetensors".into(),
                scale: 0.5,
            },
        ],
        quality: Some("high".into()),
        background: Some("transparent".into()),
        moderation: Some("low".into()),
        strength: Some(0.6),
        cond_weights: vec![1.0, 0.5, 1.5],
        ..Default::default()
    }
}

fn sent_body(request: &str) -> Value {
    let (_, payload) = request.split_once("\r\n\r\n").expect("request body");
    serde_json::from_str(payload).unwrap()
}

#[test]
fn mlx_serve_receives_its_model_settings_and_the_configured_default_size() {
    use crate::llm::profiles::ImageGenerationApi;
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user = tempfile::tempdir().unwrap();
    let mut config = selected_config(&base, user.path(), ImageGenerationApi::MlxServe);
    config
        .image
        .models
        .insert("flux".into(), image_settings("selected-image-model"));

    let route = super::current_route(&config).unwrap();
    assert_eq!(route.model, "selected-image-model");
    assert_eq!(
        route.settings,
        ["size", "steps", "seed", "strength", "loras", "cond_weights"]
    );
    assert!(route.edits);

    let out = run(&ws, &config, json!({"prompt":"dog", "output":"dog.png"}));
    assert!(!out.is_error, "{}", out.text);
    let body = sent_body(&server.join().unwrap());
    assert_eq!(body["size"], "1024x1536", "{body}");
    assert_eq!(body["steps"], 8, "{body}");
    assert_eq!(body["seed"], 42, "{body}");
    assert_eq!(body["lora_scales"], json!([1.5, 0.5]), "{body}");
    assert_eq!(body["cond_weights"], json!([1.0, 0.5, 1.5]), "{body}");
    let paths = body["lora_paths"].as_array().unwrap();
    assert_eq!(paths[0], "/loras/style.safetensors");
    // Bare names resolve inside MLX-Serve's LoRA directory.
    let detail = paths[1].as_str().unwrap();
    assert!(
        std::path::Path::new(detail).is_absolute() || crate::config::paths::home_dir().is_none(),
        "{detail}"
    );
    assert!(detail.ends_with("detail.safetensors"), "{detail}");
    // OpenAI-only settings are kept in config but never sent to MLX-Serve; strength is edit-only.
    for absent in ["quality", "background", "moderation", "strength", "image"] {
        assert!(body.get(absent).is_none(), "{absent} sent: {body}");
    }
}

#[test]
fn explicit_call_size_wins_and_openai_gets_only_its_settings() {
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user_dir = user_dir_with_key(&base);
    let mut config = config_for(&base, user_dir.path());
    config
        .image
        .models
        .insert("gpt".into(), image_settings("gpt-image-1.5"));

    let out = run(
        &ws,
        &config,
        json!({"prompt":"fox", "output":"fox.png", "size":"1536x1024"}),
    );
    assert!(!out.is_error, "{}", out.text);
    let body = sent_body(&server.join().unwrap());
    assert_eq!(body["size"], "1536x1024", "{body}");
    assert_eq!(body["quality"], "high", "{body}");
    assert_eq!(body["background"], "transparent", "{body}");
    assert_eq!(body["moderation"], "low", "{body}");
    for absent in ["steps", "seed", "lora_paths", "lora_scales", "cond_weights"] {
        assert!(body.get(absent).is_none(), "{absent} sent: {body}");
    }
}

#[test]
fn settings_for_other_models_are_ignored_and_responses_tool_gets_quality() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key(XAI_BASE);
    let mut config = selected_config(XAI_BASE, user.path(), ImageGenerationApi::Responses);
    config
        .image
        .models
        .insert("other".into(), image_settings("another-model"));
    let request = Request {
        animation: None,
        prompt: "dog",
        size: "auto",
        output: "dog.png",
        source: None,
    };
    let body = request_body(&resolve(&config).unwrap(), &request);
    assert!(body["tools"][0].get("quality").is_none(), "{body}");

    config
        .image
        .models
        .insert("mine".into(), image_settings("selected-image-model"));
    let body = request_body(&resolve(&config).unwrap(), &request);
    let tool = &body["tools"][0];
    assert_eq!(tool["quality"], "high", "{body}");
    assert_eq!(tool["background"], "transparent", "{body}");
    assert!(tool.get("steps").is_none(), "{body}");
    assert!(body.get("quality").is_none(), "{body}");
}

/// A 2×2 PNG written to `name` in the workspace, for edits to start from.
fn source_png(ws: &crate::tools::Workspace, name: &str) -> Vec<u8> {
    let png = image_bytes(image::ImageFormat::Png);
    std::fs::write(ws.root().join(name), &png).unwrap();
    png
}

#[test]
fn mlx_serve_edit_sends_the_source_and_strength_to_generations() {
    use crate::llm::profiles::ImageGenerationApi;
    let (_dir, ws) = testkit::workspace();
    let source = source_png(&ws, "fox.png");
    let (base, server) = serve_once(200, ok_body(&image_bytes(image::ImageFormat::Png)));
    let user = tempfile::tempdir().unwrap();
    let mut config = selected_config(&base, user.path(), ImageGenerationApi::MlxServe);
    let mut settings = image_settings("selected-image-model");
    settings.size = None;
    config.image.models.insert("flux".into(), settings);

    let out = run(
        &ws,
        &config,
        json!({"prompt":"make it snow", "output":"snow.png", "image":"fox.png"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("edited from fox.png"), "{}", out.text);
    let request = server.join().unwrap();
    assert!(
        request.starts_with("POST /v1/images/generations "),
        "{request}"
    );
    let body = sent_body(&request);
    assert_eq!(
        body["image"],
        base64::engine::general_purpose::STANDARD.encode(&source),
        "plain base64, no data URL"
    );
    assert_eq!(body["strength"], 0.6, "{body}");
    assert_eq!(body["prompt"], "make it snow");
    // Without a chosen size, the result follows the source's shape.
    assert!(body.get("size").is_none(), "{body}");
    // The source is only read.
    assert_eq!(std::fs::read(ws.root().join("fox.png")).unwrap(), source);
    assert!(ws.root().join("snow.png").exists());
}

#[test]
fn openai_edit_uploads_the_source_as_multipart_to_images_edits() {
    let (_dir, ws) = testkit::workspace();
    let source = source_png(&ws, "fox.png");
    let (base, server) = serve_once(200, ok_body(&image_bytes(image::ImageFormat::Png)));
    let user_dir = user_dir_with_key(&base);
    let mut config = config_for(&base, user_dir.path());
    config
        .image
        .models
        .insert("gpt".into(), image_settings("gpt-image-1.5"));

    let out = run(
        &ws,
        &config,
        json!({"prompt":"add a hat", "output":"hat.png", "image":"fox.png", "size":"1024x1024"}),
    );
    assert!(!out.is_error, "{}", out.text);
    let request = server.join().unwrap();
    assert!(request.starts_with("POST /v1/images/edits "), "{request}");
    let lower = request.to_ascii_lowercase();
    assert!(
        lower.contains("content-type: multipart/form-data; boundary=dial-image-"),
        "{request}"
    );
    assert!(lower.contains(&format!("authorization: bearer {KEY}").to_ascii_lowercase()));
    for field in [
        "name=\"model\"\r\n\r\ngpt-image-1.5\r\n",
        "name=\"prompt\"\r\n\r\nadd a hat\r\n",
        "name=\"size\"\r\n\r\n1024x1024\r\n",
        "name=\"quality\"\r\n\r\nhigh\r\n",
        "name=\"image\"; filename=\"source.png\"\r\nContent-Type: image/png\r\n\r\n",
    ] {
        assert!(request.contains(field), "missing {field:?} in {request}");
    }
    // MLX-only settings never reach OpenAI.
    assert!(!request.contains("name=\"strength\""), "{request}");
    assert!(!request.contains("name=\"steps\""), "{request}");
    assert_eq!(std::fs::read(ws.root().join("fox.png")).unwrap(), source);
}

#[test]
fn responses_edit_attaches_the_source_as_an_input_image() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key(XAI_BASE);
    let config = selected_config(XAI_BASE, user.path(), ImageGenerationApi::Responses);
    let png = image_bytes(image::ImageFormat::Png);
    let body = request_body(
        &resolve(&config).unwrap(),
        &Request {
            animation: None,
            prompt: "add a hat",
            size: "auto",
            output: "hat.png",
            source: Some(super::Source {
                relative: "fox.png".into(),
                bytes: png.clone(),
                format: super::Format::Png,
            }),
        },
    );
    let content = &body["input"][0]["content"];
    assert_eq!(content[0]["text"], "add a hat");
    assert_eq!(content[1]["type"], "input_image");
    assert_eq!(
        content[1]["image_url"],
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png)
        )
    );
    assert!(body["instructions"].as_str().unwrap().starts_with("Edit"));
}

#[test]
fn edits_refuse_unsupported_routes_and_bad_sources_before_any_request() {
    let (_dir, ws) = testkit::workspace();
    source_png(&ws, "fox.png");
    std::fs::write(ws.root().join("notes.png"), b"not an image").unwrap();
    // xAI's image route cannot edit; refusing must not contact it.
    let user = user_dir_with_key(XAI_BASE);
    let out = run(
        &ws,
        &xai_session(user.path()),
        json!({"prompt":"hat", "output":"hat.jpg", "image":"fox.png"}),
    );
    assert!(out.is_error);
    assert!(out.text.contains("not supported"), "{}", out.text);

    // An unreachable endpoint proves no request is attempted for bad sources.
    let base = "http://127.0.0.1:9/v1";
    let user_dir = user_dir_with_key(base);
    let config = config_for(base, user_dir.path());
    for (image, expected) in [
        ("missing.png", "missing.png"),
        ("notes.png", "not a PNG, JPEG, or WebP"),
        ("../outside.png", ""),
    ] {
        let out = run(
            &ws,
            &config,
            json!({"prompt":"hat", "output":"hat.png", "image":image}),
        );
        assert!(out.is_error, "{image}: {}", out.text);
        assert!(out.text.contains(expected), "{image}: {}", out.text);
        assert!(!out.text.contains("requesting image"), "{}", out.text);
    }
    let out = run(
        &ws,
        &config,
        json!({"prompt":"hat", "output":"hat.png", "image":7}),
    );
    assert!(
        out.is_error && out.text.contains("workspace image path"),
        "{}",
        out.text
    );

    let mut dalle = config.clone();
    dalle.image.model = "dall-e-3".into();
    let out = run(
        &ws,
        &dalle,
        json!({"prompt":"hat", "output":"hat.png", "image":"fox.png"}),
    );
    assert!(
        out.is_error && out.text.contains("cannot edit"),
        "{}",
        out.text
    );
    assert!(!ws.root().join("hat.png").exists());
    assert!(!ws.root().join("hat.jpg").exists());
}

#[test]
fn native_profile_routes_preserve_their_base_paths() {
    use crate::llm::profiles::ImageGenerationApi as Api;
    let user = tempfile::tempdir().unwrap();
    for (api, wire, base) in [
        (Api::Gemini, Wire::Gemini, "http://127.0.0.1:9/v1beta"),
        (
            Api::Imagen,
            Wire::Imagen,
            "http://127.0.0.1:9/publishers/google",
        ),
        (
            Api::BlackForestLabs,
            Wire::BlackForestLabs,
            "http://127.0.0.1:9/v1",
        ),
        (Api::Fal, Wire::Fal, "http://127.0.0.1:9"),
        (Api::Replicate, Wire::Replicate, "http://127.0.0.1:9/v1"),
        (Api::ComfyUi, Wire::ComfyUi, "http://127.0.0.1:9"),
    ] {
        let config = selected_config(base, user.path(), api);
        let target = resolve(&config).unwrap();
        assert_eq!(target.base_url, base, "{api:?}");
        assert_eq!(target.wire, wire);
        assert_eq!(auto_tools(&config).unwrap().len(), 1);
    }
}

#[test]
fn dedicated_native_endpoint_overrides_selected_model_and_rejects_unsafe_urls() {
    use crate::llm::profiles::ImageGenerationApi as Api;
    let user = tempfile::tempdir().unwrap();
    let mut config = selected_config("http://127.0.0.1:9/v1", user.path(), Api::Images);
    config.image.api = Some(Api::ComfyUi);
    config.image.base_url = "http://127.0.0.1:8188".into();
    config.image.model = "my-workflow".into();
    let target = resolve(&config).unwrap();
    assert_eq!(target.wire, Wire::ComfyUi);
    assert_eq!(target.model, "my-workflow");
    for base in [
        "http://remote.invalid",
        "http://user:secret@localhost:8188",
        "http://localhost:8188/#fragment",
    ] {
        config.image.base_url = base.into();
        assert!(resolve(&config).is_err(), "accepted {base}");
    }
}

#[test]
fn gemini_generation_and_edit_use_native_auth_and_inline_image_data() {
    use crate::llm::profiles::ImageGenerationApi as Api;
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    for edit in [false, true] {
        let (base, server) = serve_once(200, json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"inlineData":{"mimeType":"image/png","data":base64::engine::general_purpose::STANDARD.encode(&png)}}]}}]}).to_string());
        let user = user_dir_with_key(&base);
        let mut config = config_for(&base, user.path());
        config.image.api = Some(Api::Gemini);
        config.image.model = "gemini-2.5-flash-image".into();
        let mut args =
            json!({"prompt":"a red fox", "output":if edit {"edit.png"} else {"generated.png"}});
        if edit {
            source_png(&ws, "source.png");
            args["image"] = json!("source.png");
        }
        let out = run(&ws, &config, args);
        assert!(!out.is_error, "{}", out.text);
        let sent = server.join().unwrap();
        assert!(
            sent.starts_with("POST /v1/models/gemini-2.5-flash-image:generateContent "),
            "{sent}"
        );
        let lower = sent.to_ascii_lowercase();
        assert!(lower.contains(&format!("x-goog-api-key: {KEY}")), "{sent}");
        assert!(!lower.contains("authorization:"), "{sent}");
        let body = sent_body(&sent);
        assert_eq!(
            body["generationConfig"]["responseModalities"],
            json!(["TEXT", "IMAGE"])
        );
        assert_eq!(
            body["contents"][0]["parts"].as_array().unwrap().len(),
            if edit { 2 } else { 1 }
        );
        if edit {
            assert_eq!(std::fs::read(ws.root().join("source.png")).unwrap(), png);
        }
    }
}

#[test]
fn imagen_uses_bearer_predict_and_refuses_unsupported_output_before_submission() {
    use crate::llm::profiles::ImageGenerationApi as Api;
    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, json!({"predictions":[{"bytesBase64Encoded":base64::engine::general_purpose::STANDARD.encode(&png)}]}).to_string());
    let user = user_dir_with_key(&base);
    let mut config = config_for(&base, user.path());
    config.image.api = Some(Api::Imagen);
    config.image.model = "imagen-4.0-generate-001".into();
    let out = run(&ws, &config, json!({"prompt":"a fox","output":"out.png"}));
    assert!(!out.is_error, "{}", out.text);
    let sent = server.join().unwrap();
    assert!(
        sent.starts_with("POST /v1/models/imagen-4.0-generate-001:predict "),
        "{sent}"
    );
    assert!(
        sent.to_ascii_lowercase()
            .contains(&format!("authorization: bearer {KEY}")),
        "{sent}"
    );
    assert_eq!(sent_body(&sent)["parameters"]["sampleCount"], 1);
    config.image.base_url = "http://127.0.0.1:9/v1".into();
    let out = run(
        &ws,
        &config,
        json!({"prompt":"a fox","output":"unsupported.webp"}),
    );
    assert!(
        out.is_error && out.text.contains("WebP is not supported"),
        "{}",
        out.text
    );
    assert!(!ws.root().join("unsupported.webp").exists());
}

#[test]
fn interrupted_generation_never_submits_or_publishes() {
    let (_dir, ws) = testkit::workspace();
    let user = tempfile::tempdir().unwrap();
    let config = config_for("http://127.0.0.1:9/v1", user.path());
    let authorize = testkit::authorize_in_workspace(&ws, TOOL);
    let out = ImageGen.call_streaming(
        &ToolContext {
            workspace: &ws,
            config: &config,
            mutation_authorizer: Some(&authorize),
            confirm: None,
        },
        &json!({"prompt":"a fox", "output":"interrupted.png"}),
        &|_| {},
        &std::sync::atomic::AtomicBool::new(true),
    );
    assert!(
        out.is_error && out.text.contains("interrupted"),
        "{}",
        out.text
    );
    assert_eq!(std::fs::read_dir(ws.root()).unwrap().count(), 0);
}

fn animated_gif(frames: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for index in 0..frames {
            let shade = u8::try_from(index * 40).unwrap();
            let buffer = image::RgbaImage::from_pixel(2, 2, image::Rgba([shade, 0, 0, 255]));
            encoder.encode_frame(image::Frame::new(buffer)).unwrap();
        }
    }
    bytes
}

#[test]
fn gif_output_requests_an_animation_and_writes_it_unconverted() {
    let (_dir, ws) = testkit::workspace();
    let gif = animated_gif(3);
    let (base, server) = serve_once(200, ok_body(&gif));
    let user_dir = user_dir_with_key(&base);
    let mut config = config_for(&base, user_dir.path());
    config.image.model = "gpt-image-2.6-sunburst".into();

    let out = run(
        &ws,
        &config,
        json!({"prompt": "a waving cat", "output": "cat.gif", "frame_count": 3, "frame_duration_ms": 120}),
    );

    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("GIF animation, 3 frames"), "{}", out.text);
    assert_eq!(std::fs::read(ws.root().join("cat.gif")).unwrap(), gif);
    let request = server.join().unwrap();
    let (_, payload) = request.split_once("\r\n\r\n").expect("request body");
    let body: Value = serde_json::from_str(payload).unwrap();
    assert_eq!(body["model"], "gpt-image-2.6-sunburst", "{request}");
    assert_eq!(body["output_format"], "gif", "{request}");
    assert_eq!(body["frame_count"], 3, "{request}");
    assert_eq!(body["frame_duration_ms"], 120, "{request}");
    // Frames default to `auto` so the animation fits the provider's pixel budget.
    assert_eq!(body["size"], "auto", "{request}");
}

#[test]
fn gif_output_refuses_still_images_and_non_gif_models_before_or_after_the_request() {
    let (_dir, ws) = testkit::workspace();
    // A chosen non-GIF model is refused without a request (no server is listening).
    let user_dir = user_dir_with_key("http://127.0.0.1:9/v1");
    let config = config_for("http://127.0.0.1:9/v1", user_dir.path());
    let out = run(&ws, &config, json!({"prompt": "cat", "output": "cat.gif"}));
    assert!(
        out.is_error && out.text.contains("cannot produce animated GIFs"),
        "{}",
        out.text
    );
    // Frame controls belong to GIF output only.
    let out = run(
        &ws,
        &config,
        json!({"prompt": "cat", "output": "cat.png", "frame_count": 4}),
    );
    assert!(
        out.is_error && out.text.contains("applies only to .gif"),
        "{}",
        out.text
    );
    let out = run(
        &ws,
        &config,
        json!({"prompt": "cat", "output": "cat.gif", "frame_count": 40}),
    );
    assert!(
        out.is_error && out.text.contains("from 2 to 16"),
        "{}",
        out.text
    );
    // A still image is never passed off as an animation.
    let (base, server) = serve_once(200, ok_body(&image_bytes(image::ImageFormat::Png)));
    let user_dir = user_dir_with_key(&base);
    let mut config = config_for(&base, user_dir.path());
    config.image.model = "gpt-image-2.6-flare".into();
    let out = run(&ws, &config, json!({"prompt": "cat", "output": "cat.gif"}));
    server.join().unwrap();
    assert!(
        out.is_error && out.text.contains("returned PNG data for a GIF request"),
        "{}",
        out.text
    );
    assert!(!ws.root().join("cat.gif").exists());
}

#[test]
fn gif_replaces_only_the_built_in_default_image_model() {
    let config = Config::default();
    let mut target = super::Target {
        base_url: "https://api.openai.com/v1".into(),
        model: crate::config::image::ImageConfig::default().model,
        wire: Wire::OpenAi,
        key: String::new(),
        account_id: None,
        headers: Vec::new(),
        settings: Default::default(),
    };
    super::prepare_gif(&config, &mut target).unwrap();
    assert_eq!(target.model, super::GIF_MODEL);
    target.wire = Wire::Xai;
    let error = super::prepare_gif(&config, &mut target).unwrap_err();
    assert!(error.to_string().contains("cannot produce one"), "{error}");
}

#[test]
fn responses_gif_names_a_gif_capable_image_model_in_the_hosted_tool() {
    use crate::llm::profiles::ImageGenerationApi;
    let user = user_dir_with_key(XAI_BASE);
    let config = selected_config(XAI_BASE, user.path(), ImageGenerationApi::Responses);
    let target = resolve(&config).unwrap();
    let body = request_body(
        &target,
        &Request {
            animation: Some(super::Animation {
                frame_count: Some(6),
                frame_duration_ms: None,
            }),
            prompt: "dog",
            size: "auto",
            output: "dog.gif",
            source: None,
        },
    );
    let tool = &body["tools"][0];
    assert_eq!(body["model"], "selected-image-model");
    assert_eq!(tool["model"], super::GIF_MODEL);
    assert_eq!(tool["output_format"], "gif");
    assert_eq!(tool["frame_count"], 6);
    assert!(tool.get("frame_duration_ms").is_none());
    assert!(
        body["instructions"]
            .as_str()
            .unwrap()
            .contains("animated GIF")
    );
}

/// A minimal safetensors file (header only) at `path`.
fn safetensors(path: &std::path::Path, tensors: &[&str]) {
    let mut header = serde_json::Map::new();
    for name in tensors {
        header.insert(
            (*name).to_owned(),
            json!({"dtype": "F16", "shape": [1], "data_offsets": [0, 2]}),
        );
    }
    let header = serde_json::to_vec(&header).unwrap();
    let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&[0, 0]);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn checkpoint_role_config(model: &std::path::Path) -> Config {
    let mut config = Config::default();
    config.model_roles.insert(
        "image".into(),
        crate::llm::model_config::ModelSelection::new("mlx", model.to_str().unwrap()),
    );
    config
}

#[test]
fn downloaded_checkpoint_role_runs_on_sd_cpp_with_settings_in_its_prompt_extension() {
    let dir = tempfile::tempdir().unwrap();
    for part in ["unet", "vae"] {
        safetensors(
            &dir.path()
                .join(part)
                .join("diffusion_pytorch_model.safetensors"),
            &["w"],
        );
    }
    safetensors(&dir.path().join("text_encoder/model.safetensors"), &["w"]);
    let config = checkpoint_role_config(dir.path());
    let mut target = resolve(&config).unwrap();
    assert_eq!(target.wire, Wire::SdCpp);
    let route = super::current_route(&config).unwrap();
    assert!(route.edits && route.api.contains("stable-diffusion.cpp"));

    let request = Request {
        animation: None,
        prompt: "a lighthouse",
        size: "512x512",
        output: "out.png",
        source: None,
    };
    let body = request_body(&target, &request);
    assert_eq!(body["model"], "sd-cpp-local");
    assert_eq!(body["prompt"], "a lighthouse");
    assert_eq!(body["size"], "512x512");
    assert_eq!(body["output_format"], "png");

    target.settings.steps = Some(4);
    target.settings.seed = Some(7);
    let body = request_body(&target, &request);
    let prompt = body["prompt"].as_str().unwrap();
    let extra = prompt
        .strip_prefix("a lighthouse <sd_cpp_extra_args>")
        .and_then(|rest| rest.strip_suffix("</sd_cpp_extra_args>"))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(extra).unwrap(),
        json!({"sample_params": {"sample_steps": 4}, "seed": 7})
    );
    assert!(body.get("steps").is_none() && body.get("seed").is_none());
}

#[test]
fn mlx_quantized_packs_route_to_a_dial_launched_mlx_serve_where_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    safetensors(
        &dir.path().join("transformer/0.safetensors"),
        &["blocks.0.weight", "blocks.0.scales", "blocks.0.biases"],
    );
    safetensors(&dir.path().join("vae/0.safetensors"), &["d"]);
    safetensors(&dir.path().join("text_encoder/0.safetensors"), &["e"]);
    let config = checkpoint_role_config(dir.path());
    if crate::llm::server::image::mlx_serve_supported() {
        let target = resolve(&config).unwrap();
        assert_eq!(target.wire, Wire::MlxServe);
        assert!(super::launched_by_dial(&target));
        assert_eq!(target.model, dir.path().to_str().unwrap());
        let route = super::current_route(&config).unwrap();
        assert_eq!(route.api, "MLX-Serve (started by Dial)");
        assert!(route.settings.contains(&"steps") && route.settings.contains(&"loras"));
    } else {
        // Refused before any server starts: MLX-Serve exists only for macOS on Apple Silicon.
        let error = resolve(&config).err().unwrap().to_string();
        assert!(error.contains("Apple Silicon"), "{error}");
    }
}

#[test]
fn a_configured_mlx_serve_endpoint_is_not_launched_by_dial() {
    let mut config = Config::default();
    config.image.base_url = "http://127.0.0.1:11234/v1".into();
    config.image.model = "flux2-klein-9b-4bit".into();
    config.image.api = Some(crate::llm::profiles::ImageGenerationApi::MlxServe);
    let target = resolve(&config).unwrap();
    assert_eq!(target.wire, Wire::MlxServe);
    assert!(!super::launched_by_dial(&target));
    assert_eq!(super::current_route(&config).unwrap().api, "MLX-Serve");
}

#[test]
#[ignore = "installs MLX-Serve when missing, starts it on DIAL_TEST_MLX_IMAGE_PACK and generates one image"]
fn generates_with_a_dial_launched_mlx_serve() {
    let model = std::env::var("DIAL_TEST_MLX_IMAGE_PACK").expect("downloaded MLX image pack");
    let (_dir, ws) = testkit::workspace();
    let config = checkpoint_role_config(std::path::Path::new(&model));
    let out = run(
        &ws,
        &config,
        json!({"prompt": "a red apple on a table", "output": "apple.png", "size": "1024x1024"}),
    );
    assert!(!out.is_error, "{}", out.text);
    let bytes = std::fs::read(ws.root().join("apple.png")).unwrap();
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert!(decoded.width() >= 256 && decoded.height() >= 256);
}

#[test]
#[ignore = "starts the real sd-server (DIAL_SD_SERVER or /setup sd-cpp) on DIAL_TEST_IMAGE_CHECKPOINT and generates one image"]
fn generates_with_a_dial_launched_sd_server() {
    let model = std::env::var("DIAL_TEST_IMAGE_CHECKPOINT").expect("downloaded image checkpoint");
    let (_dir, ws) = testkit::workspace();
    let config = checkpoint_role_config(std::path::Path::new(&model));
    let out = run(
        &ws,
        &config,
        json!({"prompt": "a red apple on a table", "output": "apple.png", "size": "auto"}),
    );
    assert!(!out.is_error, "{}", out.text);
    let bytes = std::fs::read(ws.root().join("apple.png")).unwrap();
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert!(decoded.width() >= 256 && decoded.height() >= 256);
}

#[test]
fn successful_generation_caches_verified_capability_and_refusals_persist() {
    use crate::llm::catalog::image_capabilities::{
        self, ImageCapabilitySource, ImageCapabilityStatus,
    };
    use crate::llm::profiles::ImageGenerationApi;

    let (_dir, ws) = testkit::workspace();
    let png = image_bytes(image::ImageFormat::Png);
    let (base, server) = serve_once(200, ok_body(&png));
    let user = tempfile::tempdir().unwrap();
    let config = selected_config(&base, user.path(), ImageGenerationApi::MlxServe);

    let out = run(
        &ws,
        &config,
        json!({"prompt": "a cedar tree", "output": "cedar.png"}),
    );
    assert!(!out.is_error, "{}", out.text);
    let _ = server.join().unwrap();

    let cached = image_capabilities::lookup(user.path(), &config.selection())
        .expect("successful generation must cache verified capability");
    assert_eq!(cached.status, ImageCapabilityStatus::Capable);
    assert_eq!(cached.source, ImageCapabilitySource::Verified);
    assert_eq!(cached.api, Some(ImageGenerationApi::MlxServe));

    // Account refusals persist on disk and are cleared by clear_refusals.
    let auth_dir = crate::config::paths::subscription_auth_dir(user.path()).unwrap();
    super::selected::record_refusal(&auth_dir, "oaiapp_persist");
    assert!(image_capabilities::account_refused(
        &auth_dir,
        crate::llm::chatgpt::PROVIDER,
        "oaiapp_persist"
    ));
    super::clear_refusals(user.path());
    assert!(!image_capabilities::account_refused(
        &auth_dir,
        crate::llm::chatgpt::PROVIDER,
        "oaiapp_persist"
    ));
}
