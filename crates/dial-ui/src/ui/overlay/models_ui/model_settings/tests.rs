use super::*;
use crate::ui::overlay::settings::testkit::{
    Rig, ch, ctrl, key, released, remapped_keys, render, screen, status_preview, typed,
};
use crossterm::event::KeyCode;

fn mlx() -> ModelProfile {
    ModelProfile {
        provider: "mlx".into(),
        model: "local-model".into(),
        capabilities: crate::llm::profiles::ModelCapabilities {
            temperature: true,
            top_p: true,
            seed: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn go(overlay: &mut ModelSettingsOverlay, rig: &Rig, path: &str) {
    overlay.cursor = overlay.fields.iter().position(|f| f.path == path).unwrap();
    let _ = rig;
}

#[test]
fn every_tool_format_is_offered_saved_rendered_and_reset_for_local_chat_profiles() {
    use crate::llm::tool_dialect::ToolDialect;
    let rig = Rig::new();
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    go(&mut overlay, &rig, "tool_dialect");
    // The offered list is the registry's list, in registry order, with no separate copy in the UI.
    let field = overlay.fields[overlay.cursor].clone();
    let offered = overlay.choices(&field);
    assert_eq!(
        offered.iter().map(String::as_str).collect::<Vec<_>>(),
        ToolDialect::NAMES
    );
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    // Right from unset walks every name in `ToolDialect::NAMES` order; each save must parse back
    // into the same profile variant, and the value row must show it.
    for name in ToolDialect::NAMES {
        let OverlayEvent::Set { value, .. } = overlay.event(&key(KeyCode::Right), &rig.keys) else {
            panic!("expected save for {name}")
        };
        assert_eq!(value["tool_dialect"].as_str(), Some(*name));
        let saved: ModelProfile = value.try_into().unwrap();
        assert!(saved.tool_dialect.is_some(), "{name} did not parse back");
        overlay.settled(Ok(()));
        let shown = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
        assert!(
            shown
                .lines()
                .any(|line| line.contains("Tool call format") && line.contains(name)),
            "{name} not shown in the value row:\n{shown}"
        );
    }
    // One more step wraps back to the unset server-native default, which saves without the key.
    assert!(matches!(
        overlay.event(&key(KeyCode::Right), &rig.keys),
        OverlayEvent::Set { value, .. } if value.get("tool_dialect").is_none()
    ));
    overlay.settled(Ok(()));
    // Once the unset save settles, the next step restarts the cycle at the first format.
    let OverlayEvent::Set { value, .. } = overlay.event(&key(KeyCode::Right), &rig.keys) else {
        panic!("expected save")
    };
    assert_eq!(value["tool_dialect"].as_str(), Some("qwen3"));
    for provider in ["openai", "ollama"] {
        let other = ModelSettingsOverlay::new("other".into(), ModelProfile::minimal(provider, "m"));
        assert!(!other.fields.iter().any(|f| f.path == "tool_dialect"));
    }
}

#[test]
fn editor_round_trips_local_values_and_rejects_invalid_ones_with_plain_messages() {
    let overlay = ModelSettingsOverlay::new("local".into(), mlx());
    assert_eq!(
        overlay
            .candidate("local_sampling.top_k", "40")
            .unwrap()
            .local_sampling
            .unwrap()
            .top_k,
        Some(40)
    );
    assert!(overlay.candidate("local_sampling.min_p", "1.1").is_err());
    // 0 means "no operator output cap"; values above the documented maximum are refused.
    assert!(overlay.candidate("max_tokens", "0").is_ok());
    assert!(overlay.candidate("max_tokens", "1048577").is_err());
    assert!(
        overlay
            .candidate("tools", "[]\nmodel = 'different'")
            .is_err()
    );
    let message = overlay
        .candidate("temperature", "warm")
        .unwrap_err()
        .to_string();
    assert!(message.contains("quotes"), "{message}");
}

#[test]
fn context_defaults_shortcut_navigates_without_modifying_the_profile() {
    let rig = Rig::new();
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    assert!(matches!(overlay.event(&ch('d'), &rig.keys),
        OverlayEvent::Action(action) if action == "open:context-defaults"));
    assert!(overlay.profile.context_window.is_none());
    assert!(overlay.pending.is_none());
}

#[test]
fn declared_capabilities_read_as_plain_words_and_keep_the_raw_toml() {
    let overlay = ModelSettingsOverlay::new("local".into(), mlx());
    let table = overlay.table();
    let caps = table.get("capabilities").expect("capabilities table");
    let summary = ModelSettingsOverlay::capability_summary(caps);
    assert!(summary.contains("Temperature: yes"), "{summary}");
    assert!(summary.contains("Seed: yes"), "{summary}");
    assert!(summary.contains("Image input: not declared"), "{summary}");
    assert!(!summary.contains(" = "), "raw TOML leaked: {summary}");
}

#[test]
fn arrows_start_at_a_sensible_value_then_step_and_clamp() {
    let rig = Rig::new();
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    go(&mut overlay, &rig, "temperature");
    for (event, expected) in [
        (KeyCode::Right, 0.2),
        (KeyCode::Right, 0.25),
        (KeyCode::Left, 0.2),
    ] {
        let OverlayEvent::Set { value, .. } = overlay.event(&key(event), &rig.keys) else {
            panic!("expected a save")
        };
        assert_eq!(value["temperature"].as_float(), Some(expected));
        overlay.settled(Ok(()));
    }
    assert!(overlay.is_override(&overlay.fields[overlay.cursor]));
    assert!(
        matches!(overlay.event(&ch('r'), &rig.keys), OverlayEvent::Set { value, .. } if value.get("temperature").is_none())
    );
    overlay.settled(Ok(()));
    assert!(!overlay.is_override(&overlay.fields[overlay.cursor]));
}

#[test]
fn context_size_saves_validates_and_resets_for_local_and_cloud_models() {
    let rig = Rig::new();
    for provider in ["mlx", "openai", "lm-studio"] {
        let mut profile = mlx();
        profile.provider = provider.into();
        let mut overlay = ModelSettingsOverlay::new("model".into(), profile);
        go(&mut overlay, &rig, "context_window");
        assert!(matches!(
            overlay.apply("65536"),
            OverlayEvent::Set { value, .. } if value["context_window"].as_integer() == Some(65536)
        ));
        overlay.settled(Ok(()));
        assert_eq!(overlay.profile.context_window, Some(65536));
        let encoded = toml::to_string(&overlay.profile).unwrap();
        let decoded: ModelProfile = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.context_window, Some(65536));
        for invalid in ["0", "2047", "2097153", "32768.5", "-1"] {
            assert!(overlay.candidate("context_window", invalid).is_err());
        }
        assert!(matches!(
            overlay.event(&ch('r'), &rig.keys),
            OverlayEvent::Set { value, .. } if value.get("context_window").is_none()
        ));
        overlay.settled(Ok(()));
        assert_eq!(overlay.profile.context_window, None);
        assert!(matches!(
            overlay.event(&key(KeyCode::Right), &rig.keys),
            OverlayEvent::Set { value, .. } if value["context_window"].as_integer() == Some(131_072)
        ));
    }
}

#[test]
fn choices_toggles_and_typed_numbers_save_valid_profiles() {
    let rig = Rig::new();
    let mut profile = mlx();
    profile.provider = "mlx".into();
    let mut overlay = ModelSettingsOverlay::new("local".into(), profile);
    go(&mut overlay, &rig, "local_sampling.top_k");
    overlay.event(&key(KeyCode::Enter), &rig.keys);
    assert!(overlay.editor.is_some());
    for c in "25".chars() {
        overlay.event(&ch(c), &rig.keys);
    }
    assert!(
        matches!(overlay.event(&key(KeyCode::Enter), &rig.keys), OverlayEvent::Set { value, .. } if value["local_sampling"]["top_k"].as_integer() == Some(25))
    );
    overlay.settled(Ok(()));
    assert!(overlay.editor.is_none());
    go(&mut overlay, &rig, "local_sampling.min_p");
    overlay.event(&key(KeyCode::Enter), &rig.keys);
    for c in "7".chars() {
        overlay.event(&ch(c), &rig.keys);
    }
    assert!(matches!(
        overlay.event(&key(KeyCode::Enter), &rig.keys),
        OverlayEvent::None
    ));
    assert!(
        overlay.editor.is_some(),
        "an invalid value keeps the editor open"
    );
    assert!(overlay.message.as_ref().is_some_and(|(_, error)| *error));
}

#[test]
fn uncustomized_profiles_do_not_claim_dial_controls_are_provider_defaults() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
    assert!(text.contains("using inherited defaults"), "{text}");
    assert!(!text.contains("using provider defaults"), "{text}");
}

#[test]
fn edit_style_renders_inheritance_and_pin_changes_without_persisting_the_fallback() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    for inherited in ["replace", "hashline", "apply_patch"] {
        let mut overlay = ModelSettingsOverlay::new("local".into(), mlx())
            .with_inherited_edit_mode(inherited.into());
        go(&mut overlay, &rig, "edit_mode");
        let inherited_label = format!("{inherited} (inherited)");
        let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
        assert!(text.contains(&inherited_label), "{text}");
        let help = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            help.contains("Unset inherits the preferred style (default: hashline)"),
            "{text}"
        );
        assert!(
            help.contains("Other supported grammars still work"),
            "{text}"
        );

        let saved = press(&mut overlay, &rig, KeyCode::Right);
        assert_eq!(saved["edit_mode"].as_str(), Some("hashline"));
        let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
        assert!(!text.contains("(inherited)"), "{text}");
        assert!(text.contains("1 custom value"), "{text}");

        let saved = press(&mut overlay, &rig, KeyCode::Char('r'));
        assert!(!saved.contains_key("edit_mode"));
        let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
        assert!(text.contains(&inherited_label), "{text}");
        assert!(text.contains("using inherited defaults"), "{text}");

        // The optional slot reached by cycling also clears the pin, not stores the fallback.
        let saved = press(&mut overlay, &rig, KeyCode::Left);
        assert_eq!(saved["edit_mode"].as_str(), Some("patch"));
        let saved = press(&mut overlay, &rig, KeyCode::Right);
        assert!(!saved.contains_key("edit_mode"));
        let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
        assert!(text.contains(&inherited_label), "{text}");

        assert!(matches!(
            overlay.event(&key(KeyCode::Right), &rig.keys),
            OverlayEvent::Set { .. }
        ));
        overlay.settled(Err("save refused".into()));
        let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
        assert!(
            text.contains(&inherited_label) && text.contains("save refused"),
            "{text}"
        );
        assert!(overlay.profile.edit_mode.is_none());
    }
}

#[test]
fn page_shows_sections_values_and_help_and_survives_tiny_terminals() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let mut profile = mlx();
    profile.temperature = Some(0.3);
    let mut overlay = ModelSettingsOverlay::new("local".into(), profile);
    let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
    assert!(
        text.contains("Context size") && text.contains("2048 to 2097152"),
        "{text}"
    );
    go(&mut overlay, &rig, "temperature");
    let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
    for needle in [
        " Model settings",
        "SAMPLING",
        "Temperature",
        "0.3",
        "default",
        "custom value",
        "Randomness",
        "reset",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    go(&mut overlay, &rig, "local_sampling.chat_template_kwargs");
    let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
    assert!(
        text.contains("All template arguments") && text.to_lowercase().contains("chat template"),
        "{text}"
    );
    if std::env::var_os("DIAL_RENDER_MODEL_SETTINGS").is_some() {
        std::fs::create_dir_all("target/ui-previews").unwrap();
        std::fs::write("target/ui-previews/model-settings.txt", &text).unwrap();
    }
    for (width, height) in [(1, 1), (10, 3), (24, 8), (50, 15), (80, 24), (160, 50)] {
        let buffer = render(width, height, |frame| overlay.draw(frame, &ctx));
        assert_eq!(buffer.area.width, width);
    }
}

#[test]
fn detail_box_keeps_the_range_line_when_help_wraps() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    go(&mut overlay, &rig, "context_window");
    for (width, height) in [(100, 32), (60, 32)] {
        let text = screen(&render(width, height, |frame| overlay.draw(frame, &ctx)));
        assert!(text.contains("Accepts 2048 to"), "{width}x{height}: {text}");
    }
    let ascii = crate::ui::theme::Theme::dark().with_glyphs(crate::ui::theme::Glyphs::Ascii);
    let ascii_ctx = DrawCtx {
        theme: &ascii,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ascii_ctx)));
    assert!(text.contains("<-/->") && !text.contains('←'), "{text}");
}

#[test]
fn unsupported_fields_explain_how_to_enable_them_and_cloud_pages_hide_local_ones() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let mut cloud = ModelSettingsOverlay::new(
        "cloud".into(),
        ModelProfile {
            provider: "anthropic".into(),
            model: "cloud-model".into(),
            ..Default::default()
        },
    );
    assert!(
        !cloud
            .fields
            .iter()
            .any(|f| f.path.starts_with("local_sampling"))
    );
    assert!(cloud.fields.iter().any(|f| f.path == "prompt_cache"));
    go(&mut cloud, &rig, "temperature");
    let text = screen(&render(100, 32, |frame| cloud.draw(frame, &ctx)));
    assert!(text.contains("Not declared as supported"), "{text}");
    let local = ModelSettingsOverlay::new("local".into(), mlx());
    assert!(
        !local
            .fields
            .iter()
            .any(|f| f.path == "prompt_cache" || f.path == "thinking")
    );
}
#[test]
fn lmstudio_settings_expose_supported_local_controls() {
    let rig = Rig::new();
    let mut profile = mlx();
    profile.provider = "lm-studio".into();
    let mut overlay = ModelSettingsOverlay::new("LM Studio".into(), profile);
    for path in [
        "local_sampling.top_k",
        "local_sampling.min_p",
        "local_sampling.seed",
        "local_sampling.repetition_penalty",
        "local_sampling.presence_penalty",
        "local_sampling.frequency_penalty",
    ] {
        assert!(
            overlay.fields.iter().any(|f| f.path == path),
            "missing {path}"
        );
    }
    for path in [
        "local_sampling.xtc_probability",
        "local_sampling.repetition_context_size",
        "local_sampling.chat_template_kwargs",
        "prompt_cache",
    ] {
        assert!(
            !overlay.fields.iter().any(|f| f.path == path),
            "unsupported {path}"
        );
    }
    go(&mut overlay, &rig, "local_sampling.top_k");
    let candidate = overlay.candidate("local_sampling.top_k", "40").unwrap();
    assert_eq!(candidate.local_sampling.unwrap().top_k, Some(40));
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
    assert!(text.contains("Top-k"), "{text}");
}

#[test]
fn a_failed_save_keeps_the_editor_and_shows_the_reason() {
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    let mut editor = Editor::default();
    editor.set("1000");
    overlay.editor = Some(editor);
    overlay.pending = Some((overlay.profile.clone(), "saved".into()));
    overlay.settled(Err("cannot write settings\nmore detail".into()));
    assert!(overlay.editor.is_some() && overlay.pending.is_none());
    assert_eq!(
        overlay.message,
        Some(("cannot write settings".into(), true))
    );
}

#[test]
fn suggestions_are_listed_and_enter_applies_only_the_selected_one() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    overlay.suggestions = vec![
        Suggestion {
            path: "edit_mode".into(),
            global: false,
            value: serde_json::json!("apply_patch"),
            title: "Use the apply_patch edit grammar".into(),
            evidence: "edits failed 9 of 20 times under replace, 1 of 15 under apply_patch".into(),
        },
        Suggestion {
            path: "assistance.local.side_models".into(),
            global: true,
            value: serde_json::json!("reuse_main"),
            title: "Reuse the main model for side requests".into(),
            evidence: "side requests swapped the loaded model 4 times".into(),
        },
    ];
    overlay.cursor = overlay.fields.len();
    let text = screen(&render(100, 32, |frame| overlay.draw(frame, &ctx)));
    assert!(
        // Long titles are cut to the label column; the detail box shows the whole title.
        text.contains("SUGGESTIONS") && text.contains("Use the apply_patch"),
        "{text}"
    );
    assert!(text.contains("edits failed 9 of 20"), "{text}");

    // Only the selected row is saved, and only once Enter is pressed.
    overlay.cursor = overlay.fields.len();
    assert!(matches!(
        overlay.event(&key(KeyCode::Right), &rig.keys),
        OverlayEvent::None
    ));
    let OverlayEvent::Set { path, value, .. } = overlay.event(&key(KeyCode::Enter), &rig.keys)
    else {
        panic!("expected a profile save")
    };
    assert_eq!(path, "model_profiles.local");
    assert_eq!(value["edit_mode"].as_str(), Some("apply_patch"));
    assert_eq!(overlay.suggestions.len(), 2, "still listed until saved");
    overlay.settled(Ok(()));
    assert_eq!(overlay.suggestions.len(), 1);
    assert_eq!(
        overlay.profile.edit_mode,
        Some(crate::config::types::EditMode::ApplyPatch)
    );

    // A global key goes through the config path, and a failed save keeps the row.
    overlay.cursor = overlay.fields.len();
    let OverlayEvent::Set { path, value, .. } = overlay.event(&key(KeyCode::Enter), &rig.keys)
    else {
        panic!("expected a config save")
    };
    assert_eq!(path, "assistance.local.side_models");
    assert_eq!(value.as_str(), Some("reuse_main"));
    overlay.settled(Err("cannot write settings".into()));
    assert_eq!(overlay.suggestions.len(), 1);
    assert!(matches!(
        overlay.event(&key(KeyCode::Enter), &rig.keys),
        OverlayEvent::Set { .. }
    ));
    overlay.settled(Ok(()));
    assert!(overlay.suggestions.is_empty());
    assert_eq!(overlay.cursor, overlay.fields.len() - 1);
}

#[test]
fn evidence_file_offers_suggestions_for_local_models_only() {
    let dir = tempfile::tempdir().unwrap();
    let mlx_key = local_evidence::model_key("mlx", "local-model");
    let hosted_key = local_evidence::model_key("anthropic", "local-model");
    let file = serde_json::json!({
        mlx_key: {
            "stage": 2,
            "edits": {
                "replace": {"ok": 1, "failed": 9},
                "apply_patch": {"ok": 14, "failed": 1}
            }
        },
        hosted_key: {
            "stage": 2,
            "edits": {"replace": {"ok": 1, "failed": 9}}
        }
    });
    std::fs::write(dir.path().join(local_evidence::FILE), file.to_string()).unwrap();
    let base = Current {
        edit_mode: "replace".into(),
        side_models: "warn".into(),
        context_window: 32768,
        ..Current::default()
    };
    let overlay =
        ModelSettingsOverlay::new("local".into(), mlx()).with_suggestions(dir.path(), base.clone());
    assert!(
        overlay
            .suggestions
            .iter()
            .any(|s| s.path == "edit_mode" && s.value == serde_json::json!("apply_patch")),
        "{:?}",
        overlay.suggestions
    );
    let mut hosted = mlx();
    hosted.provider = "anthropic".into();
    let hosted =
        ModelSettingsOverlay::new("cloud".into(), hosted).with_suggestions(dir.path(), base);
    assert!(hosted.suggestions.is_empty());
}

/// Presses `code` on the selected row and returns the saved profile table, committing the save.
fn press(overlay: &mut ModelSettingsOverlay, rig: &Rig, code: KeyCode) -> toml::Table {
    match overlay.event(&key(code), &rig.keys) {
        OverlayEvent::Set { value, .. } => {
            overlay.settled(Ok(()));
            value.as_table().unwrap().clone()
        }
        _ => panic!("{code:?} did not save; message: {:?}", overlay.message),
    }
}

fn kwargs(table: &toml::Table) -> Option<&toml::Table> {
    crate::config::schema::get(table, "local_sampling.chat_template_kwargs")
        .and_then(toml::Value::as_table)
}

#[test]
fn template_options_get_their_own_rows_and_save_as_template_arguments() {
    let rig = Rig::new();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("chat_template.jinja"),
        r#"{%- if enable_thinking is defined and enable_thinking is false %}x{% endif %}
{%- if mode is defined and mode == "fast" %}f{% elif mode == "slow" %}s{% endif %}
{%- if not reasoning_effort is defined %}{% set reasoning_effort = "medium" %}{% endif %}"#,
    )
    .unwrap();
    let mut profile = mlx();
    profile.model = dir.path().to_str().unwrap().into();
    let mut overlay = ModelSettingsOverlay::new("local".into(), profile).with_model_files();
    let paths: Vec<&str> = overlay.fields.iter().map(|f| f.path.as_ref()).collect();
    let at = |path: &str| paths.iter().position(|p| *p == path).unwrap();
    // The detected options sit together, before the raw table of every template argument.
    assert_eq!(
        at("local_sampling.chat_template_kwargs.enable_thinking") + 3,
        at("local_sampling.chat_template_kwargs")
    );

    go(
        &mut overlay,
        &rig,
        "local_sampling.chat_template_kwargs.enable_thinking",
    );
    let saved = press(&mut overlay, &rig, KeyCode::Right);
    assert_eq!(
        kwargs(&saved).unwrap()["enable_thinking"].as_bool(),
        Some(true)
    );
    let saved = press(&mut overlay, &rig, KeyCode::Right);
    assert_eq!(
        kwargs(&saved).unwrap()["enable_thinking"].as_bool(),
        Some(false)
    );

    go(
        &mut overlay,
        &rig,
        "local_sampling.chat_template_kwargs.mode",
    );
    let saved = press(&mut overlay, &rig, KeyCode::Right);
    assert_eq!(kwargs(&saved).unwrap()["mode"].as_str(), Some("fast"));

    // A free-text option is typed without quotes.
    go(
        &mut overlay,
        &rig,
        "local_sampling.chat_template_kwargs.reasoning_effort",
    );
    overlay.event(&key(KeyCode::Enter), &rig.keys);
    for c in "high".chars() {
        overlay.event(&ch(c), &rig.keys);
    }
    let saved = press(&mut overlay, &rig, KeyCode::Enter);
    let args = kwargs(&saved).unwrap();
    assert_eq!(args["reasoning_effort"].as_str(), Some("high"));
    assert_eq!(args.len(), 3, "earlier options are kept: {args:?}");

    // Resetting each option leaves no empty argument table behind.
    for name in ["enable_thinking", "mode", "reasoning_effort"] {
        go(
            &mut overlay,
            &rig,
            &format!("local_sampling.chat_template_kwargs.{name}"),
        );
        let saved = press(&mut overlay, &rig, KeyCode::Char('r'));
        assert!(kwargs(&saved).is_none_or(|args| !args.contains_key(name)));
    }
    assert!(overlay.profile.local_sampling.is_none());
}

#[test]
fn mlx_server_rows_pick_draft_models_and_kv_cache_values_without_typing() {
    let rig = Rig::new();
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    overlay.add_model_rows(
        Vec::new(),
        vec!["/models/small".into(), "/models/tiny".into()],
    );

    go(&mut overlay, &rig, "local_runtime.draft_model");
    press(&mut overlay, &rig, KeyCode::Right);
    let runtime = overlay.profile.local_runtime.clone().unwrap();
    assert_eq!(runtime.draft_model.as_deref(), Some("/models/small"));
    go(&mut overlay, &rig, "local_runtime.num_draft_tokens");
    press(&mut overlay, &rig, KeyCode::Right);
    assert_eq!(
        overlay
            .profile
            .local_runtime
            .as_ref()
            .unwrap()
            .num_draft_tokens,
        Some(3)
    );

    // Numeric choices are saved as numbers, which validation accepts.
    go(&mut overlay, &rig, "local_runtime.kv_bits");
    press(&mut overlay, &rig, KeyCode::Right);
    go(&mut overlay, &rig, "local_runtime.kv_group_size");
    press(&mut overlay, &rig, KeyCode::Left);
    let runtime = overlay.profile.local_runtime.clone().unwrap();
    assert_eq!(
        (runtime.kv_bits, runtime.kv_group_size),
        (Some(2), Some(128))
    );
    runtime.validate().unwrap();

    // A draft model outside the found list can still be typed.
    go(&mut overlay, &rig, "local_runtime.draft_model");
    overlay.event(&key(KeyCode::Enter), &rig.keys);
    let editor = overlay.editor.as_mut().unwrap();
    assert_eq!(editor.text, "/models/small");
    editor.set("org/other-draft");
    press(&mut overlay, &rig, KeyCode::Enter);
    assert_eq!(
        overlay
            .profile
            .local_runtime
            .as_ref()
            .unwrap()
            .draft_model
            .as_deref(),
        Some("org/other-draft")
    );
}

#[test]
fn server_rows_follow_the_provider() {
    let paths = |provider: &str| {
        let mut profile = mlx();
        profile.provider = provider.into();
        profile.capabilities.seed = false;
        ModelSettingsOverlay::new("m".into(), profile)
            .fields
            .iter()
            .map(|f| f.path.to_string())
            .collect::<Vec<_>>()
    };
    assert!(paths("mlx").contains(&"local_runtime.kv_bits".to_owned()));
    assert!(!paths("mlx").contains(&"keep_alive".to_owned()));
    assert!(paths("ollama").contains(&"keep_alive".to_owned()));
    for provider in ["ollama", "lm-studio", "anthropic"] {
        assert!(
            !paths(provider)
                .iter()
                .any(|p| p.starts_with("local_runtime")),
            "{provider}"
        );
    }
}

#[test]
fn page_keys_move_by_the_visible_list_height() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    let _ = render(100, 10, |frame| overlay.draw(frame, &ctx));
    assert!(
        overlay.page < 6,
        "a short panel shows fewer rows than a fixed jump: {}",
        overlay.page
    );
    assert!(
        overlay.fields.len() > overlay.page,
        "the page must not cover every field"
    );
    overlay.event(&key(KeyCode::PageDown), &rig.keys);
    assert_eq!(overlay.cursor, overlay.page);
    overlay.event(&key(KeyCode::PageUp), &rig.keys);
    assert_eq!(overlay.cursor, 0);
}

#[test]
fn tab_and_backtab_reach_suggestion_rows_and_wrap_back() {
    let rig = Rig::new();
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    overlay.suggestions = vec![
        Suggestion {
            path: "edit_mode".into(),
            global: false,
            value: serde_json::json!("apply_patch"),
            title: "Use the apply_patch edit grammar".into(),
            evidence: "edits failed 9 of 20 times under replace".into(),
        },
        Suggestion {
            path: "assistance.local.side_models".into(),
            global: true,
            value: serde_json::json!("reuse_main"),
            title: "Reuse the main model for side requests".into(),
            evidence: "side requests swapped the loaded model 4 times".into(),
        },
    ];
    let fields = overlay.fields.len();
    let last_section = overlay.fields[fields - 1].section;
    let last_start = overlay
        .fields
        .iter()
        .position(|f| f.section == last_section)
        .unwrap();
    overlay.cursor = fields - 1;
    overlay.event(&key(KeyCode::Tab), &rig.keys);
    assert_eq!(
        overlay.cursor, fields,
        "Tab leaves the last section for the first suggestion"
    );
    overlay.event(&key(KeyCode::Tab), &rig.keys);
    assert_eq!(
        overlay.cursor, 0,
        "Tab from a suggestion wraps to the first field"
    );
    overlay.cursor = fields + 1;
    overlay.event(&key(KeyCode::BackTab), &rig.keys);
    assert_eq!(
        overlay.cursor, last_start,
        "BackTab from a suggestion lands on the last field section"
    );
}

#[test]
fn selected_tuning_names_scope_and_routes_connections_without_assigning_main() {
    let rig = Rig::new();
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx())
        .for_selected_model()
        .with_project_name("example-project");
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &|ui, w| status_preview(ui, w),
    };
    let shown = screen(&render(180, 30, |frame| overlay.draw(frame, &ctx)));
    assert!(
        shown.contains("Save to: This project (example-project)"),
        "{shown}"
    );
    assert!(shown.contains("Ctrl+B: All projects"), "{shown}");
    assert!(shown.contains("connections"), "{shown}");
    assert!(
        matches!(overlay.event(&ch('c'), &rig.keys), OverlayEvent::Action(action) if action == "open:providers")
    );
    assert!(!overlay.activates_profile());
    assert!(overlay.pending.is_none());
}

#[test]
fn selected_profile_save_does_not_claim_main_activation_or_next_request() {
    let rig = Rig::new();
    for activates_main in [false, true] {
        let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
        if !activates_main {
            overlay = overlay.for_selected_model();
        }
        go(&mut overlay, &rig, "temperature");
        assert!(matches!(overlay.apply("0.5"), OverlayEvent::Set { .. }));
        overlay.settled(Ok(()));
        let message = overlay.message.as_ref().unwrap().0.as_str();
        if activates_main {
            assert!(message.contains("saved main profile"));
        } else {
            assert!(message.contains("saved selected-model profile"));
            assert!(message.contains("main selection unchanged"));
            assert!(!message.contains("next request") && !message.contains("active turn"));
        }
    }
}

/// The default keys with confirm, cancel and the page keys moved off their defaults.
fn remapped() -> Keymap {
    let table: toml::Table = toml::from_str(
        r#""tui.select.confirm" = "Ctrl+Y"
"tui.select.cancel" = "Ctrl+G"
"tui.select.pageDown" = "Ctrl+N"
"tui.select.pageUp" = "Ctrl+P""#,
    )
    .unwrap();
    Keymap::from_table(&table).0
}

#[test]
fn remapped_keys_drive_paging_editing_and_cancel() {
    let rig = Rig::new();
    let keys = remapped();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    let _ = render(100, 12, |frame| overlay.draw(frame, &ctx));
    assert!(
        overlay.page > 0 && overlay.page < overlay.len(),
        "a short panel pages by fewer rows than it has"
    );
    let page = overlay.page;
    overlay.event(&ctrl('n'), &keys);
    assert_eq!(overlay.cursor, page, "the remapped page down moves a page");
    overlay.event(&ctrl('p'), &keys);
    assert_eq!(overlay.cursor, 0, "the remapped page up moves back");
    overlay.event(&key(KeyCode::PageDown), &keys);
    assert_eq!(overlay.cursor, 0, "PageDown is no longer bound to paging");

    overlay.cursor = overlay
        .fields
        .iter()
        .position(|f| f.path == "temperature")
        .unwrap();
    overlay.event(&ctrl('y'), &keys);
    assert!(
        overlay.editor.is_some(),
        "the remapped confirm opens the editor"
    );
    overlay.event(&key(KeyCode::Enter), &keys);
    assert!(overlay.editor.is_some(), "Enter no longer confirms");
    for event in typed("0.5") {
        overlay.event(&event, &keys);
    }
    assert!(
        matches!(overlay.event(&ctrl('y'), &keys), OverlayEvent::Set { .. }),
        "the remapped confirm saves the typed value"
    );
    overlay.settled(Ok(()));

    overlay.event(&ctrl('y'), &keys);
    overlay.event(&ctrl('g'), &keys);
    assert!(
        overlay.editor.is_none(),
        "the remapped cancel discards the editor"
    );
    assert!(
        matches!(overlay.event(&ctrl('g'), &keys), OverlayEvent::Close),
        "the remapped cancel closes the form"
    );
    assert!(
        matches!(overlay.event(&key(KeyCode::Esc), &keys), OverlayEvent::None),
        "Esc is no longer cancel"
    );
}

/// Press then release of each key: the press acts once and the release changes nothing, whether or
/// not an editor is open. Remapped confirm and cancel open, commit and discard only on their press.
#[test]
fn released_keys_never_act_and_remapped_keys_drive_the_editor() {
    let rig = Rig::new();
    let state =
        |o: &ModelSettingsOverlay| (o.cursor, o.scope, o.editor.is_some(), o.message.is_some());
    for code in [
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Tab,
        KeyCode::BackTab,
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Backspace,
        KeyCode::Char('r'),
        KeyCode::Char('s'),
        KeyCode::Char('c'),
    ] {
        let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
        go(&mut overlay, &rig, "temperature");
        let before = state(&overlay);
        overlay.event(&key(code), &rig.keys);
        let pressed = state(&overlay);
        if code == KeyCode::Char('s') {
            assert!(pressed.1 != before.1, "the press switches the scope once");
        }
        assert!(
            matches!(
                overlay.event(&released(key(code)), &rig.keys),
                OverlayEvent::None
            ),
            "{code:?} released acted on the form"
        );
        assert!(
            state(&overlay) == pressed,
            "{code:?} released changed the form"
        );
    }

    let keys = remapped_keys();
    let mut overlay = ModelSettingsOverlay::new("local".into(), mlx());
    go(&mut overlay, &rig, "temperature");
    assert!(matches!(
        overlay.event(&released(ctrl('y')), &keys),
        OverlayEvent::None
    ));
    assert!(
        overlay.editor.is_none(),
        "a released confirm opened the editor"
    );
    overlay.event(&ctrl('y'), &keys);
    assert!(matches!(
        overlay.event(&released(ctrl('y')), &keys),
        OverlayEvent::None
    ));
    overlay.event(&ch('7'), &keys);
    assert!(matches!(
        overlay.event(&released(ctrl('g')), &keys),
        OverlayEvent::None
    ));
    assert_eq!(
        overlay.editor.as_ref().map(|e| e.text.as_str()),
        Some("7"),
        "a released key changed the typed value"
    );
    let rendered = screen(&render(100, 30, |frame| {
        overlay.draw(
            frame,
            &DrawCtx {
                theme: &rig.theme,
                keys: &keys,
                status: &rig.status,
                preview_status: &status_preview,
            },
        )
    }));
    assert!(rendered.contains("Ctrl+Y save"), "{rendered}");
    overlay.event(&ctrl('g'), &keys);
    assert!(
        overlay.editor.is_none(),
        "the remapped cancel press discards the editor"
    );
}

#[test]
fn every_choice_offered_to_other_frontends_saves_and_raw_toml_is_never_needed() {
    use crate::llm::profiles::{ReasoningApi, ReasoningEffort};
    let efforts = vec![
        ReasoningEffort::Minimal,
        ReasoningEffort::Low,
        ReasoningEffort::High,
    ];
    for (provider, reasoning) in [
        ("anthropic", ReasoningApi::AnthropicBudget),
        ("anthropic", ReasoningApi::AnthropicAdaptive),
        ("openai", ReasoningApi::OpenaiEffort),
        ("openrouter", ReasoningApi::OpenaiEffort),
        ("gemini", ReasoningApi::GeminiBudget),
        ("gemini", ReasoningApi::GeminiLevel),
        ("ollama", ReasoningApi::None),
        ("lm-studio", ReasoningApi::None),
        ("mlx", ReasoningApi::None),
    ] {
        let mut profile = mlx();
        profile.provider = provider.into();
        profile.capabilities.reasoning = reasoning;
        if reasoning != ReasoningApi::None {
            profile.capabilities.reasoning_efforts = efforts.clone();
        }
        let overlay = ModelSettingsOverlay::new("model".into(), profile);
        for row in overlay.rows() {
            assert_ne!(row.kind, "toml", "{provider} {}", row.path);
            assert_ne!(row.path, "capabilities");
            if row.unsupported.is_some() {
                if let Some(needs) = row.needs {
                    assert!(
                        overlay.fields.iter().any(|f| f.path == needs),
                        "{provider} {} points at the missing row {needs}",
                        row.path
                    );
                }
                continue;
            }
            for option in &row.options {
                overlay.edit(&row.path, option).unwrap_or_else(|error| {
                    panic!("{provider} {reasoning:?} {} = {option}: {error}", row.path)
                });
            }
            if let Some(range) = row.range {
                for value in [range.min, range.max] {
                    let text = number_text(value, range.int);
                    overlay.edit(&row.path, &text).unwrap_or_else(|error| {
                        panic!("{provider} {reasoning:?} {} = {text}: {error}", row.path)
                    });
                }
            }
        }
    }
}

#[test]
fn dependent_settings_change_together_and_explain_what_they_wait_for() {
    use crate::llm::profiles::ReasoningApi;
    let mut profile = mlx();
    profile.provider = "anthropic".into();
    profile.capabilities.reasoning = ReasoningApi::AnthropicBudget;
    let edit = |profile: &ModelProfile, path: &str, text: &str| {
        ModelSettingsOverlay::new("m".into(), profile.clone())
            .edit(path, text)
            .unwrap_or_else(|error| panic!("{path} = {text}: {error}"))
    };
    let on = edit(&profile, "thinking", "true");
    assert_eq!(on.thinking_budget, Some(4096));
    let off = edit(&on, "thinking", "false");
    assert_eq!((off.thinking, off.thinking_budget), (Some(false), None));
    assert_eq!(edit(&off, "temperature", "0.5").temperature, Some(0.5));

    let mut local = mlx();
    let waiting = ModelSettingsOverlay::new("m".into(), local.clone());
    let row = |overlay: &ModelSettingsOverlay, path: &str| {
        overlay.rows().into_iter().find(|r| r.path == path).unwrap()
    };
    assert_eq!(
        row(&waiting, "local_runtime.num_draft_tokens").needs,
        Some(DRAFT_MODEL)
    );
    assert!(waiting.edit("local_runtime.kv_group_size", "64").is_err());
    local = edit(&local, "local_runtime.kv_bits", "8");
    local = edit(&local, "local_runtime.kv_group_size", "64");
    local = edit(&local, "local_runtime.kv_bits", "");
    assert!(
        local
            .local_runtime
            .is_none_or(|runtime| runtime.kv_group_size.is_none())
    );
}

#[test]
fn lists_and_template_arguments_take_plain_text() {
    let overlay = ModelSettingsOverlay::new("m".into(), mlx());
    let tools = overlay.edit("tools", "read, grep, read").unwrap().tools;
    assert_eq!(tools, Some(vec!["read".to_owned(), "grep".to_owned()]));
    let path = format!("{TEMPLATE_KWARGS}.enable_thinking");
    let profile = overlay.edit(&path, "false").unwrap();
    let overlay = ModelSettingsOverlay::new("m".into(), profile);
    let row = overlay.rows().into_iter().find(|r| r.path == path).unwrap();
    assert_eq!(row.value.as_deref(), Some("false"));
    assert_eq!(
        overlay.value(&path),
        Some(toml::Value::Boolean(false)),
        "the argument keeps its type"
    );
    assert!(
        overlay
            .edit(&format!("{TEMPLATE_KWARGS}.a.b"), "1")
            .is_err()
    );
}

#[test]
fn added_instructions_keep_their_lines_and_blank_resets_them() {
    let overlay = ModelSettingsOverlay::new("local".into(), mlx());
    let text = "Answer briefly.\n\n- Use \"quotes\" & {{ braces }}\n";
    let saved = overlay.edit("system_instructions", text).unwrap();
    assert_eq!(saved.system_instructions.as_deref(), Some(text));
    let reopened = ModelSettingsOverlay::new("local".into(), saved);
    let row = |overlay: &ModelSettingsOverlay, path: &str| {
        overlay.rows().into_iter().find(|row| row.path == path)
    };
    let shown = row(&reopened, "system_instructions").unwrap();
    assert_eq!((shown.kind, shown.value.as_deref()), ("block", Some(text)));
    let reset = reopened.edit("system_instructions", " \n").unwrap();
    assert!(reset.system_instructions.is_none());
}

#[test]
fn stop_strings_are_a_list_for_every_local_sampler_and_say_when_they_are_ignored() {
    for provider in ["mlx", "lm-studio", "ollama"] {
        let overlay =
            ModelSettingsOverlay::new("local".into(), ModelProfile::minimal(provider, "m"));
        let saved = overlay.edit("local_sampling.stop", "END, ###").unwrap();
        assert_eq!(
            saved.local_sampling.unwrap().stop.unwrap(),
            ["END", "###"],
            "{provider}"
        );
    }
    let hosted = ModelSettingsOverlay::new("c".into(), ModelProfile::minimal("anthropic", "m"));
    let has = |path: &str| hosted.fields.iter().any(|f| f.path == path);
    assert!(!has("local_sampling.stop"));
    assert!(has("system_instructions"));

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.json"), r#"{"vision_config":{}}"#).unwrap();
    let vision = ModelProfile::minimal("mlx", dir.path().to_str().unwrap());
    let rows = ModelSettingsOverlay::new("v".into(), vision).rows();
    let stop = rows
        .iter()
        .find(|r| r.path == "local_sampling.stop")
        .unwrap();
    assert!(stop.unsupported.unwrap().contains("MLX-VLM"));
}
