use super::*;
use crate::llm::local_format::gguf_fixtures::{header, string, uint32};
use std::fs;

fn float32(value: f32) -> Vec<u8> {
    let mut bytes = 6u32.to_le_bytes().to_vec();
    bytes.extend(value.to_le_bytes());
    bytes
}

#[test]
fn generation_config_values_are_recommended() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join(GENERATION_CONFIG),
        r#"{"do_sample": true, "temperature": 0.6, "top_p": 0.95, "top_k": 20, "min_p": 0.0}"#,
    )
    .unwrap();
    let found = recommended_sampling(root.path().to_str().unwrap()).unwrap();
    assert_eq!(
        found,
        RecommendedSampling {
            temperature: Some(0.6),
            top_p: Some(0.95),
            top_k: Some(20),
            min_p: Some(0.0),
            repetition_penalty: None,
            source: GENERATION_CONFIG,
        }
    );
}

#[test]
fn do_sample_false_recommends_greedy_instead_of_inactive_sampler_values() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join(GENERATION_CONFIG),
        r#"{"do_sample": false, "temperature": 0.7, "top_k": 40}"#,
    )
    .unwrap();
    assert_eq!(
        read_model(root.path()),
        Some(RecommendedSampling {
            temperature: Some(0.0),
            source: GENERATION_CONFIG,
            ..Default::default()
        })
    );
}

#[test]
fn invalid_values_are_dropped_individually() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(GENERATION_CONFIG);
    fs::write(
        &path,
        r#"{"temperature": 3.0, "top_p": 0.0, "top_k": 0, "min_p": 1.0}"#,
    )
    .unwrap();
    assert_eq!(read_model(root.path()), None);

    fs::write(
        &path,
        r#"{"temperature": 3.0, "top_p": 0.9, "top_k": 5000, "min_p": 0.05}"#,
    )
    .unwrap();
    assert_eq!(
        read_model(root.path()),
        Some(RecommendedSampling {
            temperature: None,
            top_p: Some(0.9),
            top_k: None,
            min_p: Some(0.05),
            repetition_penalty: None,
            source: GENERATION_CONFIG,
        })
    );
}

#[test]
fn gguf_header_sampling_keys_are_recommended() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("model.gguf");
    fs::write(
        &file,
        header(&[
            ("general.architecture", string("llama")),
            ("general.sampling.temp", float32(0.8)),
            ("general.sampling.top_p", float32(0.9)),
            ("general.sampling.top_k", uint32(40)),
            ("general.sampling.min_p", float32(5.0)),
        ]),
    )
    .unwrap();
    let found = recommended_sampling(file.to_str().unwrap()).unwrap();
    assert_eq!(found.source, GGUF_METADATA);
    assert_eq!(found.temperature, Some(f64::from(0.8f32)));
    assert_eq!(found.top_p, Some(f64::from(0.9f32)));
    assert_eq!(found.top_k, Some(40));
    assert_eq!(
        found.min_p, None,
        "min_p 5.0 is outside [0, 1) and is dropped"
    );
}

#[test]
fn generation_config_wins_over_gguf_when_both_are_usable() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join(GENERATION_CONFIG), r#"{"top_k": 20}"#).unwrap();
    fs::write(
        root.path().join("model.gguf"),
        header(&[
            ("general.architecture", string("llama")),
            ("general.sampling.top_k", uint32(40)),
        ]),
    )
    .unwrap();
    let found = read_model(root.path()).unwrap();
    assert_eq!((found.source, found.top_k), (GENERATION_CONFIG, Some(20)));
}

#[test]
fn missing_or_unrecommended_models_have_no_sampling() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(recommended_sampling("/nonexistent/dial-model-path"), None);
    assert_eq!(recommended_sampling(root.path().to_str().unwrap()), None);
    fs::write(
        root.path().join(GENERATION_CONFIG),
        r#"{"eos_token_id": 2}"#,
    )
    .unwrap();
    assert_eq!(recommended_sampling(root.path().to_str().unwrap()), None);
}

/// A repetition penalty is read from `generation_config.json`, with the greedy case keeping it, and
/// each value is range-checked alone (a penalty outside (0, 2] is dropped).
#[test]
fn generation_config_repetition_penalty_is_validated_per_value() {
    let cases = [
        (r#"{"repetition_penalty": 1.05}"#, Some(1.05)),
        (r#"{"repetition_penalty": 0.0}"#, None),
        (r#"{"repetition_penalty": 2.5}"#, None),
        (
            r#"{"do_sample": false, "repetition_penalty": 1.1}"#,
            Some(1.1),
        ),
    ];
    for (config, expected) in cases {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(GENERATION_CONFIG), config).unwrap();
        let found = read_model(root.path()).and_then(|sampling| sampling.repetition_penalty);
        assert_eq!(found, expected, "{config}");
    }
}

/// GGUF `general.sampling.penalty_repeat` is recommended on its own, and a usable
/// `generation_config.json` penalty takes precedence over the header's.
#[test]
fn gguf_penalty_repeat_is_recommended_and_generation_config_wins() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("model.gguf");
    fs::write(
        &file,
        header(&[
            ("general.architecture", string("llama")),
            ("general.sampling.penalty_repeat", float32(1.05)),
        ]),
    )
    .unwrap();
    let found = recommended_sampling(file.to_str().unwrap()).unwrap();
    assert_eq!(found.source, GGUF_METADATA);
    assert_eq!(found.repetition_penalty, Some(f64::from(1.05f32)));

    fs::write(
        root.path().join(GENERATION_CONFIG),
        r#"{"repetition_penalty": 1.2}"#,
    )
    .unwrap();
    let found = read_model(root.path()).unwrap();
    assert_eq!(
        (found.source, found.repetition_penalty),
        (GENERATION_CONFIG, Some(1.2))
    );
}

/// A `generation_config.json` holding only `repetition_penalty` must not hide the GGUF sampler
/// values. The penalty still wins over the header's, and a header penalty-only source is replaced.
#[test]
fn penalty_only_generation_config_keeps_gguf_samplers() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join(GENERATION_CONFIG),
        r#"{"repetition_penalty": 1.2}"#,
    )
    .unwrap();
    fs::write(
        root.path().join("model.gguf"),
        header(&[
            ("general.architecture", string("llama")),
            ("general.sampling.temp", float32(0.8)),
            ("general.sampling.top_k", uint32(40)),
            ("general.sampling.penalty_repeat", float32(1.05)),
        ]),
    )
    .unwrap();
    let found = read_model(root.path()).unwrap();
    assert_eq!(found.source, GGUF_METADATA);
    assert_eq!(found.top_k, Some(40));
    assert_eq!(found.temperature, Some(f64::from(0.8f32)));
    assert_eq!(found.repetition_penalty, Some(1.2));

    fs::write(
        root.path().join("model.gguf"),
        header(&[
            ("general.architecture", string("llama")),
            ("general.sampling.penalty_repeat", float32(1.05)),
        ]),
    )
    .unwrap();
    let found = read_model(root.path()).unwrap();
    assert_eq!(
        (found.source, found.repetition_penalty),
        (GENERATION_CONFIG, Some(1.2))
    );
}

/// A penalty alone is a recommendation but not a sampling selection, so callers can report the
/// server's defaults as the source of temperature, top-p, top-k and min-p.
#[test]
fn penalty_only_recommendation_selects_no_sampler_values() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("model.gguf");
    for (keys, selects) in [
        (
            vec![("general.sampling.penalty_repeat", float32(1.05))],
            false,
        ),
        (
            vec![
                ("general.sampling.penalty_repeat", float32(1.05)),
                ("general.sampling.top_k", uint32(40)),
            ],
            true,
        ),
    ] {
        let mut metadata = vec![("general.architecture", string("llama"))];
        metadata.extend(keys);
        fs::write(&file, header(&metadata)).unwrap();
        let found = read_model(&file).unwrap();
        assert!(found.repetition_penalty.is_some());
        assert_eq!(found.has_sampler_values(), selects);
    }
}
