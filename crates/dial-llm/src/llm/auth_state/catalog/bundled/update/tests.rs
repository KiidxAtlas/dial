use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

#[test]
fn signed_updates_are_atomic_and_preserve_route_authority() {
    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let public = key.public_key().as_ref();
    let sign = |rows| {
        let payload = serde_json::to_vec(&json!({
            "schema": "dial-model-cards-v1", "expires": 100,
            "models": {"openai": rows}
        }))
        .unwrap();
        [key.sign(&payload).as_ref(), &payload].concat()
    };
    let mut file: ModelFile = serde_json::from_value(json!({
        "models": {"openai": [{"id":"old", "c":100, "w":"responses"}]}
    }))
    .unwrap();
    let old = json!({"id":"old", "c":200});
    let new = json!({"id":"new", "c":500, "r":1, "t":"effort", "e":["high"], "f":["no-sampling"]});
    let signed = sign(json!([old, new]));
    let mut tampered = signed.clone();
    tampered[0] ^= 1;
    assert!(apply(&mut file, &tampered, public, 99).is_err());
    assert!(apply(&mut file, &signed, public, 100).is_err());
    for invalid in [
        json!({"id":"x", "base_url":"https://invalid.example"}),
        json!({"id":"x", "w":"responses"}),
        json!({"id":"OLD"}),
        json!({"id":"x", "e":["high"]}),
        json!({"id":"x", "t":"effort", "e":["high","high"]}),
        json!({"id":"x", "c":0}),
        json!({"id":"x", "d":"high"}),
        json!({"id":"x", "m":{"high":"custom"}}),
        json!({"id":"x", "p":[-1,2,3,4]}),
        old.clone(),
    ] {
        assert!(
            apply(&mut file, &sign(json!([old, invalid])), public, 99).is_err(),
            "{invalid}"
        );
        assert_eq!(file.models["openai"][0].c, Some(100));
        assert_eq!(file.models["openai"].len(), 1);
    }
    assert_eq!(apply(&mut file, &signed, public, 99), Ok(2));
    let index = super::super::index_models(file);
    let rows = &index["openai"].entries;
    assert_eq!(rows[0].context_window, Some(200));
    assert_eq!(
        rows[0].protocol,
        Some(crate::llm::model_config::ApiProtocol::Responses)
    );
    assert_eq!(rows[1].context_window, Some(500));
    assert_eq!(rows[1].facts, [ModelFact::NoSampling]);
}

#[test]
fn startup_consumes_only_valid_signed_cards() {
    // Run the process-global lazy catalog in isolation, without mutating the test runner's env.
    const CHILD: &str = "DIAL_TEST_MODEL_CARD_CHILD";
    if let Ok(expected) = std::env::var(CHILD) {
        let card = super::super::bundled_model("openai", "fixture-model-0001");
        if expected == "valid" {
            assert_eq!(card.unwrap().context_window, Some(130_000));
            assert_eq!(super::super::update_status(), Ok(Some(1)));
        } else {
            assert!(card.is_none());
            assert!(super::super::update_status().is_err());
        }
        assert!(super::super::bundled_model("openai", "codex-mini-latest").is_some());
        return;
    }
    let key = Ed25519KeyPair::from_seed_unchecked(&[11; 32]).unwrap();
    let payload = br#"{"schema":"dial-model-cards-v1","expires":4102444800,"models":{"openai":[{"id":"fixture-model-0001","c":130000}]}}"#;
    let mut data = [key.sign(payload).as_ref(), payload.as_slice()].concat();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cards.signed");
    for expected in ["valid", "tampered"] {
        std::fs::write(&path, &data).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("startup_consumes_only_valid_signed_cards")
            .env(CHILD, expected)
            .env(
                "DIAL_MODEL_CARDS_PUBLIC_KEY",
                STANDARD.encode(key.public_key()),
            )
            .env("DIAL_MODEL_CARDS", &path)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        data[0] ^= 1;
    }
}
