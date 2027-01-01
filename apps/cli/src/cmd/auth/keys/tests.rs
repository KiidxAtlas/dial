use super::*;

#[test]
fn changing_a_reviewed_endpoint_refuses_both_retargeted_save_and_remove() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().into()).unwrap();
    let [global, _] = layout.config_files();
    let original = "https://original.invalid/v1";
    let changed = "https://changed.invalid/v1";
    let config = |base| format!("[providers.work]\nbase_url = '{base}'\n");
    dial::platform::atomic::write_private(&global, config(original).as_bytes()).unwrap();
    let reviewed = endpoints(&layout)
        .unwrap()
        .into_iter()
        .find(|row| row.id == "work")
        .unwrap();
    let first = SecretToken::new("synthetic-first".into());
    let next = SecretToken::new("synthetic-next".into());
    apply(&layout, &reviewed, Some(&first)).unwrap();

    dial::platform::atomic::write_private(&global, config(changed).as_bytes()).unwrap();
    assert!(apply(&layout, &reviewed, Some(&next)).is_err());
    assert!(apply(&layout, &reviewed, None).is_err());
    assert_eq!(
        catalog::credential_token(&layout.user_dir, original)
            .unwrap()
            .as_deref(),
        Some(first.as_str())
    );
    assert_eq!(
        catalog::credential_token(&layout.user_dir, changed).unwrap(),
        None
    );
}

#[test]
fn optional_verification_saves_nothing_when_unverifiable_or_unlisted() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().into()).unwrap();
    let [global, _] = layout.config_files();
    let custom = "https://custom.invalid/v1";
    let config = format!("[providers.work]\nbase_url = '{custom}'\n");
    dial::platform::atomic::write_private(&global, config.as_bytes()).unwrap();
    let rows = endpoints(&layout).unwrap();
    let work = rows
        .iter()
        .find(|row| row.id == "work")
        .cloned()
        .expect("custom endpoint listed");
    assert!(!verifiable(&work));
    let mut token = SecretToken::new("synthetic-key".into());
    assert!(apply_verified(&layout, &work, &mut token).is_err());
    assert_eq!(
        catalog::credential_token(&layout.user_dir, custom).unwrap(),
        None
    );

    // A verifiable provider at a destination not on the reviewed list is refused before any
    // network request.
    let closed = "http://127.0.0.1:9/v1";
    let unlisted = KeyEndpoint {
        id: "openai".into(),
        label: "OpenAI".into(),
        base_url: closed.into(),
    };
    assert!(verifiable(&unlisted));
    let mut token = SecretToken::new("synthetic-key".into());
    let error = apply_verified(&layout, &unlisted, &mut token).unwrap_err();
    assert!(error.to_string().contains("review it again"), "{error:#}");
    assert_eq!(
        catalog::credential_token(&layout.user_dir, closed).unwrap(),
        None
    );

    let router = |base_url: &str| KeyEndpoint {
        id: "openrouter".into(),
        label: String::new(),
        base_url: base_url.into(),
    };
    assert!(verifiable(&router(catalog::OPENROUTER_BASE_URL)));
    assert!(!verifiable(&router("https://proxy.invalid/api/v1")));
}

#[test]
fn search_services_are_offered_and_save_without_verification() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().into()).unwrap();
    let rows = endpoints(&layout).unwrap();
    for key in &web::SEARCH_KEYS {
        assert!(rows.contains(&key.endpoint()), "{}", key.name());
    }
    let exa = rows.iter().find(|row| row.id == "search:exa").unwrap();
    assert!(!verifiable(exa));
    let token = SecretToken::new("synthetic-search".into());
    apply(&layout, exa, Some(&token)).unwrap();
    assert!(catalog::stored_credential_urls(&layout.user_dir).contains(&exa.base_url));
    apply(&layout, exa, None).unwrap();
    assert!(catalog::stored_credential_urls(&layout.user_dir).is_empty());
}
