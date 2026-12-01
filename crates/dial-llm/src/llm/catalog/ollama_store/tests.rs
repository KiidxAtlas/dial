use super::*;
use crate::llm::local_format::gguf_fixtures::{header, string, uint32};
use serde_json::json;

fn put_blob(root: &Path, n: u64, media: &str, bytes: &[u8]) -> serde_json::Value {
    let sha = format!("{n:064x}");
    fs::write(root.join("blobs").join(format!("sha256-{sha}")), bytes).unwrap();
    json!({"digest":format!("sha256:{sha}"), "mediaType":media, "size":bytes.len()})
}

#[test]
fn stopped_ollama_lists_only_complete_installed_embedding_models_for_its_local_route() {
    let store = tempfile::tempdir().unwrap();
    let root = store.path();
    fs::create_dir(root.join("blobs")).unwrap();
    let config = put_blob(
        root,
        0,
        "application/vnd.docker.container.image.v1+json",
        br#"{"model_format":"gguf"}"#,
    );
    for (n, name, pool, wrong_size) in [
        (
            1,
            "registry.ollama.ai/library/custom/latest",
            Some("bert.pooling_type"),
            false,
        ),
        (
            2,
            "registry.ollama.ai/team/alt/f16",
            Some("bert.pooling_type"),
            false,
        ),
        (
            3,
            "registry.ollama.ai/library/embed-by-name-only/latest",
            None,
            false,
        ),
        (
            4,
            "registry.ollama.ai/library/fake/latest",
            Some("other.pooling_type"),
            false,
        ),
        (
            5,
            "registry.ollama.ai/library/incomplete/latest",
            Some("bert.pooling_type"),
            true,
        ),
        (
            6,
            "custom.example.net/user/repo/abc",
            Some("bert.pooling_type"),
            false,
        ),
    ] {
        let mut fields = vec![("general.architecture", string("bert"))];
        if let Some(pool) = pool {
            fields.push((pool, uint32(1)));
        }
        let mut blob = put_blob(
            root,
            n,
            "application/vnd.ollama.image.model",
            &header(&fields),
        );
        if wrong_size {
            blob["size"] = json!(blob["size"].as_u64().unwrap() + 1);
        }
        let path = root.join("manifests").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            json!({"schemaVersion":2, "config":config, "layers":[blob]}).to_string(),
        )
        .unwrap();
    }
    let ollama = ProviderSpec {
        base_url: "http://127.0.0.1:11434".into(),
        ..Default::default()
    };
    let mut rows = installed(root, &ollama, |_| true);
    rows.sort_by(|a, b| a.label.cmp(&b.label));
    assert_eq!(
        rows.iter()
            .map(|row| row.selection.model.as_str())
            .collect::<Vec<_>>(),
        [
            "custom.example.net/user/repo:abc",
            "custom:latest",
            "team/alt:f16"
        ]
    );
    for row in rows {
        assert!(row.available && row.is_embedding() && !row.supports_chat());
        assert_eq!(row.selection.provider, "ollama");
        assert_eq!(
            row.selection.base_url.as_deref(),
            Some(ollama.base_url.as_str())
        );
        assert_eq!(row.selection.protocol, Some(ApiProtocol::Ollama));
    }
    for unsupported in [
        ProviderSpec {
            base_url: "https://model.example/v1".into(),
            ..ollama.clone()
        },
        ProviderSpec {
            base_url: format!("{}/proxy/v1", ollama.base_url),
            ..ollama.clone()
        },
        ProviderSpec {
            protocol: Some(ApiProtocol::ChatCompletions),
            ..ollama.clone()
        },
        ProviderSpec {
            enabled: false,
            ..ollama.clone()
        },
    ] {
        assert!(installed(root, &unsupported, |_| true).is_empty());
    }
    let pending = installed(root, &ollama, |name| name == "custom:latest");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].selection.model, "custom:latest");
}
