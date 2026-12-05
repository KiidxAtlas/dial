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
