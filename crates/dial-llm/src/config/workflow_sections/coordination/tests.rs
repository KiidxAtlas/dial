use crate::config::{Config, schema};

#[test]
fn coordination_rejects_unknown_fields_and_wrong_types() {
    assert!(toml::from_str::<Config>("[coordination]\nenabeld = false\n").is_err());
    assert!(toml::from_str::<Config>("[coordination]\nenabled = 'false'\n").is_err());
    assert!(toml::from_str::<Config>("[coordination]\nauto_wake = 'false'\n").is_err());
}

#[test]
fn coordination_settings_are_typed_and_require_restart() {
    for (path, default) in [
        ("coordination.enabled", true),
        ("coordination.auto_wake", false),
    ] {
        let setting = schema::registry()
            .iter()
            .find(|setting| setting.path == path)
            .unwrap();
        assert_eq!(setting.kind, schema::Kind::Bool, "{path}");
        assert_eq!(
            setting.default_value(),
            Some(toml::Value::Boolean(default)),
            "{path}"
        );
        assert!(setting.restart, "{path}");
    }
}
