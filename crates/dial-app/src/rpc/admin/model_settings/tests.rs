use super::*;
use crate::config::settings_store::{Scope, load_layer};

#[test]
fn a_model_row_saves_resets_and_rejects_bad_values_without_changing_the_main_model() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(dir.path(), dir.path().join("user")).unwrap();
    let none = toml::Table::new();
    let target = json!({"provider":"lm-studio", "model_id":"qwen/test"});
    let save = |path: &str, value: Value| {
        let mut params = target.clone();
        params["path"] = json!(path);
        params["value"] = value;
        set(&layout, &none, &params)
    };
    let shown = |path: &str| {
        let config = settings_store::load_config(&layout, &none).unwrap();
        let page = get(&config, &target).unwrap();
        page["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["path"] == path)
            .unwrap_or_else(|| panic!("missing row {path}"))["value"]
            .clone()
    };

    assert_eq!(shown("temperature"), Value::Null);
    save("temperature", json!("0.4")).unwrap();
    assert_eq!(shown("temperature"), json!("0.4"));
    assert!(save("temperature", json!("9")).is_err());
    assert!(save("provider", json!("openai")).is_err());
    assert_eq!(shown("temperature"), json!("0.4"));
    save("temperature", Value::Null).unwrap();
    assert_eq!(shown("temperature"), Value::Null);

    // Clients draw controls from these fields, so limits and dependencies must arrive with the rows.
    let config = settings_store::load_config(&layout, &none).unwrap();
    let page = get(&config, &json!({"provider":"mlx", "model_id":"org/test"})).unwrap();
    let row = |path: &str| {
        let rows = page["settings"].as_array().unwrap();
        rows.iter().find(|row| row["path"] == path).unwrap().clone()
    };
    assert_eq!(row("temperature")["range"]["max"], json!(2.0));
    assert_eq!(
        row("local_runtime.num_draft_tokens")["needs"],
        json!("local_runtime.draft_model")
    );
    assert_eq!(row("capabilities.temperature")["optional"], json!(false));

    let saved = load_layer(&layout, Scope::Global).unwrap();
    assert!(saved.get("model").is_none());
    assert!(saved.get("model_profile").is_none());
}
