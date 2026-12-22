use super::*;

#[test]
fn artifact_id_rejects_empty_and_unsafe_characters() {
    assert!(ArtifactId::new("").is_err());
    assert!(ArtifactId::new("../secret").is_err());
    assert!(ArtifactId::new("bad id").is_err());
    assert!(ArtifactId::new("a".repeat(257)).is_err());
    assert_eq!(
        ArtifactId::new("abc-123_4.5:6").unwrap().as_str(),
        "abc-123_4.5:6"
    );
}

#[test]
fn artifact_meta_validates_bounds_and_round_trips() {
    let digest = "a".repeat(64);
    let meta = ArtifactMeta {
        id: ArtifactId::new(&digest).unwrap(),
        content_type: "text/plain".into(),
        size: 1024,
        origin: ArtifactOrigin::ToolOutput,
        privacy: PrivacyClass::SessionPrivate,
        location: ArtifactLocation::Spool {
            uri: format!("artifact://{digest}"),
        },
        version: ArtifactVersion::Sha256 { digest },
    };
    meta.validate().unwrap();
    assert_eq!(meta.uri(), format!("artifact://{}", meta.id.as_str()));
    let json = serde_json::to_string(&meta).unwrap();
    let decoded: ArtifactMeta = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, meta);

    let traversal = ArtifactMeta {
        location: ArtifactLocation::Workspace {
            relative_path: "../etc/passwd".into(),
        },
        ..meta.clone()
    };
    assert!(traversal.validate().is_err());

    let bad_digest = ArtifactMeta {
        version: ArtifactVersion::Sha256 {
            digest: "not-hex".into(),
        },
        ..meta
    };
    assert!(bad_digest.validate().is_err());
}

#[test]
fn privacy_classes_stay_distinct() {
    assert_ne!(
        PrivacyClass::UserSupplied,
        PrivacyClass::CredentialRestricted
    );
    assert_ne!(PrivacyClass::UserSupplied, PrivacyClass::WorkspacePublic);
    assert_ne!(PrivacyClass::SessionPrivate, PrivacyClass::Ephemeral);
}
