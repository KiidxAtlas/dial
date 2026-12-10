use super::*;
use serde_json::json;

#[test]
fn absent_or_null_returns_none() {
    assert_eq!(parse(&json!({})).unwrap(), None);
    assert_eq!(parse(&json!({"identity_context": null})).unwrap(), None);
}

#[test]
fn only_a_leading_hey_word_starts_a_voice_address() {
    assert_eq!(
        voice_address("  HeY, Émile, read this"),
        Some("Émile, read this")
    );
    assert_eq!(voice_address("hey Atlas Smith"), Some("Atlas Smith"));
    for heard in [
        "",
        "hey",
        "hey, ",
        "heyday Atlas",
        "after hey Atlas",
        "👋 Atlas",
    ] {
        assert_eq!(voice_address(heard), None, "{heard}");
    }
}

#[test]
fn parses_full_identity_payload() {
    let params = json!({
        "identity_context": {
            "id": "vue-lead",
            "name": "Vue Lead",
            "address_name": "Mira Chen",
            "description": "Owns UI craft",
            "agents_md": "Keep components small.",
            "resources_dir": "/tmp/identities/vue-lead",
            "files": [{
                "name": "handbook.pdf",
                "path": "/tmp/identities/vue-lead/files/handbook.pdf",
                "kind": "pdf",
                "note": "Design tokens"
            }],
            "links": [{
                "url": "https://vuejs.org",
                "title": "Vue Docs",
                "usage": "Use script setup",
                "content": "Composition API overview"
            }],
            "docs": [{
                "title": "State Guide",
                "topic": "Frontend",
                "content": "Prefer reactive stores."
            }]
        }
    });
    let parsed = parse(&params).unwrap().unwrap();
    assert_eq!(parsed.id, "vue-lead");
    assert_eq!(parsed.name, "Vue Lead");
    assert_eq!(parsed.files.len(), 1);
    assert_eq!(parsed.links.len(), 1);
    assert_eq!(parsed.docs.len(), 1);
}

#[test]
fn rejects_invalid_id_and_relative_resources_dir() {
    assert!(parse(&json!({"identity_context": {"id": "../bad", "name": "Bad"}})).is_err());
    assert!(
        parse(&json!({
            "identity_context": {
                "id": "ok-id",
                "name": "Ok",
                "resources_dir": "relative/path"
            }
        }))
        .is_err()
    );
}

#[test]
fn rejects_malformed_address_names() {
    for address_name in [json!(2), json!("a".repeat(MAX_NAME_BYTES + 1))] {
        let error = parse(&json!({"identity_context": {
            "id": "ok-id", "name": "Ok", "address_name": address_name
        }}))
        .unwrap_err();
        assert!(error.contains("identity_context.address_name"), "{error}");
    }
}
