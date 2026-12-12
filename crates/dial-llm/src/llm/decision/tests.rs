use super::*;
use crate::llm::fake;

fn config(url: &str) -> Config {
    let mut config = Config::default();
    let mut selection = omni::selection(&config);
    selection.base_url = Some(url.to_string());
    config.model_roles.insert("decision".into(), selection);
    config
}

const OPTIONS: &[(&str, &str)] = &[("blue", "blue"), ("triangle", "triangle")];

#[test]
fn omni_startup_requires_implicit_endpoint_and_respects_cancellation() {
    let mut cfg = Config::default();
    assert!(!runtime::managed(&cfg));
    assert!(!runtime::managed(&config(omni::DEFAULT_ENDPOINT)));
    cfg.model_roles
        .insert("decision".into(), omni::selection(&cfg));
    assert!(runtime::managed(&cfg));
    let cancelled = Arc::new(AtomicBool::new(true));
    assert_eq!(
        runtime::Runtime::default()
            .prepare(&cfg, &cancelled)
            .unwrap_err()
            .to_string(),
        "cancelled"
    );
}

#[test]
fn omni_limits_route_and_payload() {
    for base in [
        "https://localhost:8080",
        "http://localhost:8080@host:80",
        "http://10.0.0.2:80",
        "http://localhost:0",
        "http://127.0.0.1:8080/v1",
    ] {
        assert!(endpoint(&config(base)).is_err());
    }
    let server = fake::serve(vec![]);
    let config = config(&server.url);
    for image in [
        "https://example.org/image",
        "file:///image",
        "data:image/png;base64,../file",
    ] {
        assert!(
            choose(
                &config,
                "color?",
                OPTIONS,
                "state",
                Media {
                    images: &[image.into()],
                    audio: &[]
                },
                1,
                Default::default()
            )
            .is_err()
        );
    }
    assert!(
        choose(
            &config,
            "color?",
            OPTIONS,
            "state",
            Media::default(),
            1,
            Arc::new(AtomicBool::new(true))
        )
        .is_err()
    );
    assert!(server.requests().is_empty());
}

#[test]
fn omni_sends_joint_media_and_rejects_invalid_answers() {
    for (choice, confidence, ok) in [
        ("blue", 0.96, true),
        ("red", 0.99, false),
        ("triangle", 1.5, false),
    ] {
        let server = fake::serve(vec![fake::json(
            200,
            &json!({"answers":{"choice":{"choice":choice,"confidence":confidence}}}),
        )]);
        let images = ["data:image/png;base64,eA==".to_string()];
        let audio = ["data:audio/wav;base64,eA==".to_string()];
        let answer = choose(
            &config(&server.url),
            "color?",
            OPTIONS,
            "state",
            Media {
                images: &images,
                audio: &audio,
            },
            1,
            Default::default(),
        );
        assert_eq!(answer.is_ok(), ok);
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert!(fake::request_line(&requests[0]).starts_with("POST /v1/systemone "));
        let body = fake::body(&requests[0]);
        assert_eq!(body["images"], json!(images));
        assert_eq!(body["files"], json!(audio));
        assert_eq!(body["questions"]["choice"]["type"], "choice");
    }
}

#[test]
#[ignore = "requires a local d1-Omni-2B llama-server at DIAL_TEST_OMNI"]
fn omni_live_choice() {
    let answer = choose(
        &config(&std::env::var("DIAL_TEST_OMNI").unwrap()),
        "Which of these is a color?",
        OPTIONS,
        "Synthetic model compatibility check.",
        Media::default(),
        15,
        Default::default(),
    )
    .unwrap();
    assert_eq!(answer.label, "blue");
    assert!(answer.confidence.is_some());
}
