use super::*;

fn runtime(draft: Option<&str>) -> LocalRuntime {
    LocalRuntime {
        draft_model: draft.map(str::to_string),
        ..LocalRuntime::default()
    }
}

#[test]
fn default_runtime_adds_no_server_flags() {
    assert!(LocalRuntime::default().is_default());
    assert!(LocalRuntime::default().server_args().is_empty());
}

#[test]
fn builds_draft_and_kv_flags_in_order() {
    let value = LocalRuntime {
        draft_model: Some("mlx-community/draft-0.5b".into()),
        num_draft_tokens: Some(5),
        kv_bits: Some(4),
        kv_group_size: Some(32),
        quantized_kv_start: Some(2048),
        ..Default::default()
    };
    value.validate().unwrap();
    assert_eq!(
        value.server_args(),
        [
            "--draft-model=mlx-community/draft-0.5b",
            "--num-draft-tokens=5",
            "--kv-bits=4",
            "--kv-group-size=32",
            "--quantized-kv-start=2048",
        ]
    );
}

#[test]
fn draft_without_count_uses_mlx_default() {
    let args = runtime(Some("/models/draft")).server_args();
    assert_eq!(
        args[1],
        format!("--num-draft-tokens={DEFAULT_NUM_DRAFT_TOKENS}")
    );
}

#[test]
fn rejects_invalid_combinations() {
    let count_without_draft = LocalRuntime {
        num_draft_tokens: Some(3),
        ..LocalRuntime::default()
    };
    assert!(
        count_without_draft
            .validate()
            .unwrap_err()
            .to_string()
            .contains("requires draft_model")
    );

    let group_without_bits = LocalRuntime {
        kv_group_size: Some(64),
        ..LocalRuntime::default()
    };
    assert!(
        group_without_bits
            .validate()
            .unwrap_err()
            .to_string()
            .contains("requires kv_bits")
    );

    let start_without_bits = LocalRuntime {
        quantized_kv_start: Some(5000),
        ..LocalRuntime::default()
    };
    assert!(
        start_without_bits
            .validate()
            .unwrap_err()
            .to_string()
            .contains("requires kv_bits")
    );
}

#[test]
fn rejects_out_of_range_values() {
    let bits = LocalRuntime {
        kv_bits: Some(5),
        ..LocalRuntime::default()
    };
    assert!(
        bits.validate()
            .unwrap_err()
            .to_string()
            .contains("kv_bits must be one of")
    );

    let group = LocalRuntime {
        kv_bits: Some(8),
        kv_group_size: Some(16),
        ..LocalRuntime::default()
    };
    assert!(
        group
            .validate()
            .unwrap_err()
            .to_string()
            .contains("kv_group_size must be one of")
    );

    let count = LocalRuntime {
        draft_model: Some("d".into()),
        num_draft_tokens: Some(0),
        ..LocalRuntime::default()
    };
    assert!(
        count
            .validate()
            .unwrap_err()
            .to_string()
            .contains("between 1 and 16")
    );
}

#[test]
fn auto_and_blank_mean_unset_in_toml() {
    let parsed: LocalRuntime =
        toml::from_str("draft_model = \"\"\nnum_draft_tokens = \"auto\"\nkv_bits = \"AUTO\"\n")
            .unwrap();
    assert!(parsed.is_default());
    let auto_draft: LocalRuntime = toml::from_str("draft_model = \"auto\"\n").unwrap();
    assert!(auto_draft.is_default());
    let text = toml::to_string(&LocalRuntime::default()).unwrap();
    assert!(
        !text.contains("kv_bits"),
        "unset fields must not serialize: {text}"
    );
}

/// Auto picks the only loader that can run an architecture instead of demanding a manual pin;
/// shared architectures must agree with the default advertised by the picker.
#[test]
fn auto_uses_the_only_capable_gguf_loader() {
    use crate::llm::local_format::gguf_fixtures::{header, string};
    let dir = tempfile::tempdir().unwrap();
    let file = |arch: &str| {
        let path = dir.path().join(format!("{arch}.gguf"));
        std::fs::write(&path, header(&[("general.architecture", string(arch))])).unwrap();
        path
    };
    let atomic_only = GgufLoader::resolve(&file("inkling2"), LocalEngine::Auto);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert!(atomic_only.is_ok_and(|loader| loader == GgufLoader::Atomic));
    } else {
        assert!(atomic_only.is_err(), "no capable loader off Apple Silicon");
    }
    let qwen = file("qwen2");
    let default = LocalEngine::default_for(
        crate::llm::local_format::LocalFormat::Gguf,
        GgufEngines::Both,
    )
    .unwrap();
    assert_eq!(
        GgufLoader::resolve(&qwen, LocalEngine::Auto).unwrap(),
        GgufLoader::resolve(&qwen, default).unwrap()
    );
    assert_eq!(
        GgufLoader::resolve(&qwen, LocalEngine::LlamaCpp).unwrap(),
        GgufLoader::LlamaCpp
    );
}

#[test]
fn local_engine_ids_labels_recipes_and_gguf_loaders_cover_all_runtimes() {
    use crate::llm::local_format::{
        LocalFormat,
        gguf_fixtures::{header, string},
    };
    let all = [
        LocalEngine::Auto,
        LocalEngine::Mlx,
        LocalEngine::MlxServe,
        LocalEngine::VllmMlx,
        LocalEngine::MuseInference,
        LocalEngine::LlamaCpp,
        LocalEngine::Atomic,
        LocalEngine::IkLlama,
        LocalEngine::MistralRs,
        LocalEngine::Vllm,
        LocalEngine::Sglang,
        LocalEngine::Exl3,
    ];
    for engine in all {
        let serialized = serde_json::to_string(&engine).unwrap();
        assert_eq!(serialized, format!("\"{}\"", engine.id()));
        let parsed: LocalEngine = serde_json::from_str(&serialized).unwrap();
        assert_eq!(parsed, engine);
        assert!(!engine.label().is_empty());
        if engine == LocalEngine::Auto {
            assert!(engine.recipe_id().is_none());
        } else {
            assert!(engine.recipe_id().is_some(), "{engine:?} needs a recipe_id");
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let qwen = dir.path().join("qwen2.gguf");
    std::fs::write(&qwen, header(&[("general.architecture", string("qwen2"))])).unwrap();
    assert_eq!(
        GgufLoader::resolve(&qwen, LocalEngine::IkLlama).unwrap(),
        GgufLoader::IkLlama
    );
    assert_eq!(
        GgufLoader::resolve(&qwen, LocalEngine::MistralRs).unwrap(),
        GgufLoader::MistralRs
    );
    let mlx_choices = LocalEngine::choices(LocalFormat::Mlx, GgufEngines::Unknown);
    assert!(mlx_choices.contains(&LocalEngine::Auto));
    assert!(mlx_choices.contains(&LocalEngine::MistralRs));
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert!(mlx_choices.contains(&LocalEngine::Mlx));
        assert!(mlx_choices.contains(&LocalEngine::MlxServe));
        assert!(mlx_choices.contains(&LocalEngine::VllmMlx));
        assert_eq!(
            LocalEngine::default_for(LocalFormat::Mlx, GgufEngines::Unknown),
            Some(LocalEngine::Mlx)
        );
    }
}
