use super::*;
use search_providers::DomainFilter;
use serde_json::json;

fn fixture() -> (tempfile::TempDir, Config) {
    let root = tempfile::tempdir().unwrap();
    let user_dir = root.path().join("private");
    let config = Config {
        state_dir: user_dir.join("projects/example"),
        user_dir,
        project_root: root.path().join("workspace"),
        ..Config::default()
    };
    (root, config)
}

fn query(filter: &DomainFilter) -> Query<'_> {
    Query {
        text: "private query",
        limit: 3,
        recency: None,
        today: 20000,
        intent: None,
        filter,
    }
}

fn found() -> Found {
    Found {
        provider: Provider::Exa,
        answer: None,
        domain_note: Some("domain filtered".into()),
        results: vec![SearchResult {
            title: "source".into(),
            url: "https://example.org/".into(),
            snippet: "snippet".into(),
        }],
    }
}

#[test]
fn reuse_is_opt_in_private_and_bound_to_project_request_and_account() {
    let (_root, mut config) = fixture();
    let filter = DomainFilter::default();
    let query = query(&filter);
    let args = json!({"cache":true});
    let key = "test-account-one";
    let run = |config: &Config, args: &Value, key: &str| {
        search(
            config,
            args,
            &[Provider::Exa],
            &query,
            &|_| Some(key.to_string()),
            &Client::new(),
            |_| Ok(found()),
        )
        .unwrap()
    };
    assert!(!run(&config, &json!({}), key).1);
    assert!(!config.state_dir.exists());
    assert!(!run(&config, &args, key).1);
    let (hit, cached) = run(&config, &args, key);
    assert!(cached);
    assert_eq!(hit.results, found().results);
    assert!(hit.domain_note.unwrap().contains("domain filtered"));
    let dir = config.state_dir.join("web-search");
    let path = std::fs::read_dir(dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let bytes = std::fs::read_to_string(&path).unwrap();
    assert!(!bytes.contains(key));
    assert!(!bytes.contains(query.text));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    assert!(!run(&config, &json!({"cache":false}), key).1);
    assert!(!run(&config, &args, "test-account-two").1);
    assert!(
        !run(
            &config,
            &json!({"cache":true,"domains":["example.org"]}),
            key
        )
        .1
    );
    config.project_root = config.project_root.with_file_name("other");
    assert!(!run(&config, &args, key).1);
}

#[test]
fn expiration_honors_http_veto_and_local_limits_and_rejects_future_or_corrupt_records() {
    let (_root, config) = fixture();
    let filter = DomainFilter::default();
    for (recency, ttl, expected) in [
        (None, 11, 11),
        (None, 300, 120),
        (Some(search_providers::Recency::Day), 300, 60),
    ] {
        let query = Query {
            recency,
            ..query(&filter)
        };
        let slot = || {
            Slot::new(
                &config,
                &json!({"cache":true}),
                Provider::Exa,
                &query,
                &|_| Some("test-key".into()),
            )
            .unwrap()
        };
        slot().store(&found(), 100, ttl);
        let stored = slot();
        assert!(stored.read(99, &query).is_none());
        assert!(stored.read(100 + expected - 1, &query).is_some());
        assert!(stored.read(100 + expected, &query).is_none());
        std::fs::write(&stored.path, b"bad").unwrap();
        assert!(stored.read(100, &query).is_none());
        slot().store(&found(), 100, 0);
        assert!(stored.read(100, &query).is_none());
    }
}

#[test]
fn empty_fallback_reflected_credentials_and_oversized_results_are_not_stored() {
    let (_root, config) = fixture();
    let filter = DomainFilter::default();
    let slot = || {
        Slot::new(
            &config,
            &json!({"cache":true}),
            Provider::Exa,
            &query(&filter),
            &|_| Some("test-key".into()),
        )
        .unwrap()
    };
    for rejected in [
        Found {
            results: vec![],
            ..found()
        },
        Found {
            provider: Provider::Brave,
            ..found()
        },
        Found {
            answer: Some("test-key".into()),
            ..found()
        },
        Found {
            answer: Some("a".repeat(MAX_BYTES)),
            ..found()
        },
    ] {
        slot().store(&rejected, 100, 30);
        assert!(!config.state_dir.exists());
    }
}
