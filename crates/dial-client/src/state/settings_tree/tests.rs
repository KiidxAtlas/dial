use super::*;
use serde_json::json;

#[test]
fn settings_tree_groups_by_section_and_marks_modified_values() {
    let schema = vec![
        json!({"key": "approval", "section": "safety", "label": "Approval Mode", "kind": "enum", "default": "ask"}),
        json!({"key": "theme", "section": "appearance", "label": "Theme", "kind": "string", "default": "graphite"}),
    ];
    let mut values = BTreeMap::new();
    values.insert("approval".into(), json!("auto"));
    let sections = SettingsTreeBuilder::build(&schema, &values);
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].id, "appearance");
    assert!(!sections[0].fields[0].modified);
    assert_eq!(sections[1].id, "safety");
    assert!(sections[1].fields[0].modified);
    assert_eq!(sections[1].fields[0].value, json!("auto"));
}

#[test]
fn wire_tables_preserve_layers_and_redaction_without_matching_sibling_prefixes() {
    let saved = SavedSetting::from_rows(&[
        json!({"key":"providers.a.url", "scope":"global", "value":"local"}),
        json!({"key":"providers.a.token", "scope":"project", "value":"***", "redacted":true}),
        json!({"key":"providers_extra.a", "value":42}),
    ]);
    for schema in [json!({"kind_name":"table"}), json!({"kind":"Toml(...)"})] {
        let field = SettingsTreeBuilder::resolve("providers", &schema, &saved);
        assert_eq!(field.value, json!({"a":{"url":"local", "token":"***"}}));
        assert_eq!(field.source.as_deref(), Some("project"));
        assert_eq!(field.member_sources["a"], "project");
        assert_eq!(field.leaf_sources["a.url"], "global");
        assert!(field.redacted);
        assert!(!field.modified);
    }
}

#[test]
fn saved_values_use_schema_defaults_and_numeric_equivalence() {
    let schema = json!({"default": 1});
    for (value, expected, modified) in [
        (Value::Null, json!(1), false),
        (json!(1.0), json!(1.0), false),
        (json!(2), json!(2), true),
    ] {
        let saved = SavedSetting::from_rows(&[json!({"key":"n", "value":value, "scope":"other"})]);
        let field = SettingsTreeBuilder::resolve("n", &schema, &saved);
        assert_eq!(field.value, expected);
        assert_eq!(field.modified, modified);
        assert_eq!(field.source, None);
    }
}
