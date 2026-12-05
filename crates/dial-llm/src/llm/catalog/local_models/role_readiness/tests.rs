use super::*;
use crate::llm::catalog::local_model_metadata;
use crate::llm::local_format::gguf_fixtures::{header, string, uint32};
use crate::llm::model_config::ModelSelection;
use std::fs;

fn discovered(path: &Path) -> ModelEntry {
    ModelEntry {
        selection: ModelSelection::new("mlx", path.to_str().unwrap()),
        label: "a downloaded model".into(),
        source: "fixture cache".into(),
        available: true,
        metadata: local_model_metadata(path),
    }
}

#[test]
fn gguf_embedding_candidates_stay_visible_but_need_an_embedding_route() {
    let root = tempfile::tempdir().unwrap();
    for (arch, pooling, expected) in [
        ("bert", 0, ModelKind::Embedding),
        ("qwen3", 3, ModelKind::Embedding),
        ("qwen3", 4, ModelKind::Rerank),
        ("future_arch", 0, ModelKind::Unknown),
    ] {
        let file = root.path().join("does-not-establish-purpose.gguf");
        fs::write(
            &file,
            header(&[
                ("general.architecture", string(arch)),
                (&format!("{arch}.pooling_type"), uint32(pooling)),
            ]),
        )
        .unwrap();
        let entry = discovered(&file);
        assert_eq!(entry.metadata.kind, expected);
        let roles = local_checkpoint_readiness(&Config::default(), &entry);
        match expected {
            ModelKind::Embedding => {
                assert_eq!(roles.len(), 1);
                assert_eq!(roles[&Role::Embedding].state, ReadinessState::NeedsSetup);
                assert_eq!(
                    roles[&Role::Embedding].reason_code.as_deref(),
                    Some("gguf_embedding_runner_missing")
                );
            }
            ModelKind::Rerank => assert!(roles.is_empty()),
            ModelKind::Unknown => {
                assert_eq!(roles.len(), 3);
                assert!(
                    roles
                        .values()
                        .all(|r| r.state == ReadinessState::Unverified)
                );
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn incomplete_image_checkpoint_remains_visible_only_in_inventory() {
    let cache = tempfile::tempdir().unwrap();
    let path = cache
        .path()
        .join("models--fixture--image/snapshots/revision");
    for component in ["transformer", "text_encoder", "vae"] {
        fs::create_dir_all(path.join(component)).unwrap();
        fs::write(path.join(component).join("weights.safetensors"), b"fixture").unwrap();
    }
    fs::write(
        path.join("model_index.json"),
        br#"{
        "_class_name":"FixturePipeline", "transformer":["diffusers","FixtureTransformer"],
        "vae":["diffusers","FixtureVAE"], "text_encoder_2":["transformers","FixtureEncoder"]
    }"#,
    )
    .unwrap();
    let candidates = || super::super::scan_hf_cache(cache.path(), None, &|_| true, true);
    assert!(super::super::local_models(cache.path(), None).is_empty());
    let rows = candidates();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].available);
    let readiness = local_checkpoint_readiness(&Config::default(), &rows[0]);
    assert_eq!(readiness.len(), 1);
    assert_eq!(readiness[&Role::Image].state, ReadinessState::NeedsSetup);
    assert_eq!(
        readiness[&Role::Image].reason_code.as_deref(),
        Some("image_components_missing")
    );

    fs::create_dir(path.join("text_encoder_2")).unwrap();
    fs::write(path.join("text_encoder_2/weights.safetensors"), b"fixture").unwrap();
    let index = path.join("vae/diffusion_pytorch_model.safetensors.index.json");
    fs::write(
        &index,
        br#"{"weight_map":{"a":"weights.safetensors","b":"missing.safetensors"}}"#,
    )
    .unwrap();
    assert_eq!(
        candidates().len(),
        1,
        "an incomplete shard set is still incomplete"
    );
    fs::write(path.join("vae/missing.safetensors"), b"fixture").unwrap();
    assert!(candidates().is_empty());
    assert_eq!(super::super::local_models(cache.path(), None).len(), 1);
}
