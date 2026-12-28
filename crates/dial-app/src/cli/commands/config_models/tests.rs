use super::*;

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

const PIPE: Style = Style {
    color: false,
    ascii: false,
    width: None,
};

#[test]
fn model_words_are_commands_or_a_filter() {
    use clap::{Args as _, FromArgMatches as _};
    let parse = |items: &[&str]| {
        let command = ModelsArgs::augment_args(clap::Command::new("models"));
        let matches =
            command.try_get_matches_from(std::iter::once("models").chain(items.iter().copied()))?;
        ModelsArgs::from_arg_matches(&matches)
    };
    // `dial models <provider> --json` is a scripting contract.
    let filtered = parse(&["openrouter", "--json"]).unwrap();
    assert_eq!(
        (filtered.action, filtered.filter),
        (None, words(&["openrouter"]))
    );
    assert!(filtered.json);
    for (typed, expected) in [
        (
            &["ls", "xai"][..],
            ModelsAction::List {
                filter: words(&["xai"]),
            },
        ),
        (
            &["find", "qwen", "coder"],
            ModelsAction::Find {
                pattern: words(&["qwen", "coder"]),
            },
        ),
        (&["check"], ModelsAction::Check { filter: vec![] }),
        (&["status", "--json"], ModelsAction::Status),
    ] {
        assert_eq!(parse(typed).unwrap().action, Some(expected), "{typed:?}");
    }
    assert!(parse(&["find"]).is_err());
}

#[test]
fn redacts_only_credential_keys() {
    assert!(is_secret_key("endpoint.api_key"));
    assert!(is_secret_key("auth.token"));
    assert!(!is_secret_key("endpoint.api_key_env"));
    assert!(!is_secret_key("model"));
    assert!(is_secret_key("X-Api-Key"));
    assert!(is_secret_key("refresh-token"));
    for key in [
        "harness.max_tokens",
        "efficiency.history_token_cap",
        "max_output_tokens",
        "tokenizer",
        "reasoning.token_budget",
    ] {
        assert!(!is_secret_key(key), "{key}");
        assert_eq!(display_value(key, &4096.into()), "4096");
    }
}

#[test]
fn flattens_and_looks_up_dotted_keys() {
    let table: toml::Table = toml::from_str(
        "model = \"m\"\n[endpoint]\nbase_url = \"http://x\"\n[sandbox]\nmode = \"ro\"\n",
    )
    .unwrap();
    let keys: Vec<String> = flatten(&table).into_iter().map(|(k, _)| k).collect();
    assert_eq!(keys, vec!["endpoint.base_url", "model", "sandbox.mode"]);
    assert_eq!(
        lookup(&table, "sandbox.mode").and_then(|v| v.as_str()),
        Some("ro")
    );
    assert!(lookup(&table, "sandbox.missing").is_none());
}

#[test]
fn parses_scalars_and_falls_back_to_string() {
    assert_eq!(parse_value("true"), toml::Value::Boolean(true));
    assert_eq!(parse_value("42"), toml::Value::Integer(42));
    assert_eq!(parse_value("[1, 2]").as_array().map(Vec::len), Some(2));
    assert_eq!(
        parse_value("hello world"),
        toml::Value::String("hello world".into())
    );
}

#[test]
fn value_with_extra_assignments_is_rejected_instead_of_truncated() {
    for raw in ["1\nother = 2", "\"x\"\n[ui]\nmotion = \"off\""] {
        let error = parse_value_checked(raw).expect_err(raw);
        assert!(
            error.to_string().contains("more than one TOML assignment"),
            "{error}"
        );
        assert_eq!(
            parse_value(raw),
            toml::Value::String(raw.to_owned()),
            "{raw:?}"
        );
    }
    assert_eq!(parse_value_checked("7").unwrap(), toml::Value::Integer(7));
}

#[test]
fn table_has_header_and_aligned_rows() {
    let table = format_table(&PIPE, &[], &Config::default());
    assert!(table.starts_with("PROVIDER"));
    assert_eq!(table.lines().count(), 1);
}

#[test]
fn model_list_exposes_declared_purpose_without_reading_source_prose() {
    let entry: ModelEntry = serde_json::from_value(serde_json::json!({
        "selection": {"provider":"custom", "model":"vectors"},
        "label":"vectors", "source":"operator endpoint", "available":true,
        "context_window":null, "metadata":{"kind":"embedding"}
    }))
    .unwrap();
    let table = format_table(&PIPE, &[entry], &Config::default());
    assert!(table.lines().next().unwrap().contains("KIND"));
    let cells: Vec<_> = table.lines().nth(1).unwrap().split_whitespace().collect();
    assert_eq!(&cells[..4], &["custom", "vectors", "embedding", "yes"]);
}

#[test]
fn model_kind_cli_filter_accepts_declared_types_and_rejects_typos() {
    for kind in ["chat", "embedding", "rerank", "image", "audio", "unknown"] {
        let matches = <ModelsArgs as clap::Args>::augment_args(clap::Command::new("models"))
            .try_get_matches_from(["models", "find", "custom", "--kind", kind])
            .unwrap();
        let args = <ModelsArgs as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
        assert_eq!(args.kind.as_deref(), Some(kind));
        assert_eq!(
            args.action,
            Some(ModelsAction::Find {
                pattern: words(&["custom"])
            })
        );
    }
    assert!(
        <ModelsArgs as clap::Args>::augment_args(clap::Command::new("models"))
            .try_get_matches_from(["models", "--kind", "embeddng"])
            .is_err()
    );
}

#[test]
fn config_display_shows_migrated_role_keys() {
    let legacy: toml::Table = toml::from_str("[model_roles]\nslow = \"big\"\n").unwrap();
    let shown = migrate_for_display(legacy);
    assert!(lookup(&shown, "model_roles.slow").is_none());
    assert_eq!(
        lookup(&shown, "model_roles.coach"),
        Some(&toml::Value::String("big".into()))
    );
}

#[test]
fn nested_credentials_are_redacted_in_text_and_json() {
    let table: toml::Table = toml::from_str(
        r#"
            max_tokens = 4096
            api_key_env = "KEY_NAME"
            [auth]
            access_token = "hidden-token"
            password = "hidden-password"
            [[headers]]
            name = "Authorization"
            value = { literal = "hidden-header" }
        "#,
    )
    .unwrap();
    let value = toml::Value::Table(table);
    for output in [
        display_value("endpoint", &value),
        serde_json::to_string(&redacted_value("endpoint", &value)).unwrap(),
    ] {
        for secret in ["hidden-token", "hidden-password", "hidden-header"] {
            assert!(!output.contains(secret), "{output}");
        }
        assert!(output.contains("4096") && output.contains("KEY_NAME"));
        assert!(output.contains("<redacted>"));
    }
}

#[test]
fn config_display_uses_runtime_defaults_overlay_and_hook_merging() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    let global = "[[hooks]]\nevent='pre_tool_use'\ncommand=['global-policy']\n";
    let local = "[[hooks]]\nevent='post_tool_use'\ncommand=['fmt']\n";
    for (path, content) in layout.config_files().iter().zip([global, local]) {
        crate::platform::atomic::private_dir(path.parent().unwrap()).unwrap();
        settings_store::write_private(path, content.as_bytes()).unwrap();
    }
    let overlay: toml::Table = toml::from_str(
        "model='launch-model'\n[[hooks]]\nevent='pre_tool_use'\ncommand=['global-policy']\n",
    )
    .unwrap();
    let table = merged(&layout, &overlay).unwrap();
    assert_eq!(
        lookup(&table, "model").and_then(toml::Value::as_str),
        Some("launch-model")
    );
    assert_eq!(table["hooks"].as_array().unwrap().len(), 2);
    assert!(lookup(&table, "harness.max_tokens").is_some());
    let runtime = settings_store::load_config(&layout, &overlay).unwrap();
    assert_eq!(table, toml::Table::try_from(runtime).unwrap());
}

#[test]
fn unknown_keys_suggest_the_closest_setting() {
    let known = words(&["ui.motion", "ui.history_limit", "model"]);
    assert_eq!(closest_key("UI.Motion", &known), Some("ui.motion"));
    assert_eq!(closest_key("motion", &known), Some("ui.motion"));
    assert_eq!(
        closest_key("ui.histroy_limit", &known),
        Some("ui.history_limit")
    );
    assert_eq!(closest_key("nonexistent.key", &known), None);
}

#[test]
fn set_accepts_switch_words_and_negative_values() {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        action: ConfigAction,
    }
    let parsed = Cli::try_parse_from(["dial", "set", "ui.history_limit", "-1"]).unwrap();
    assert!(matches!(parsed.action, ConfigAction::Set { value, .. } if value == "-1"));
    let table = toml::Table::new();
    let off = crate::config::schema::coerce_value(&table, "ui.motion", parse_value("off"));
    assert_eq!(off, toml::Value::Boolean(false));
    let yes = crate::config::schema::coerce_value(&table, "ui.motion", parse_value("Yes"));
    assert_eq!(yes, toml::Value::Boolean(true));
    // Text settings keep the word.
    let text = crate::config::schema::coerce_value(&table, "model", parse_value("off"));
    assert_eq!(text, toml::Value::String("off".into()));
    let error =
        crate::config::schema::check_value_for(&table, "ui.history_limit", &parse_value("20000"))
            .unwrap_err();
    assert!(error.contains("an integer from 0 to 10000"), "{error}");
    let error = crate::config::schema::check_value_for(&table, "ui.motion", &parse_value("maybe"))
        .unwrap_err();
    assert!(error.contains("true or false"), "{error}");
}
