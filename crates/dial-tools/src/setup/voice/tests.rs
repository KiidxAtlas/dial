use super::*;
#[cfg(unix)]
use crate::config::settings_store::{self, Scope};

#[test]
fn recipes_use_serialized_choices_and_only_matching_rows() {
    for (path, choice, id) in [
        (
            "voice.tts.backend",
            serde_json::to_value(TtsBackendChoice::Piper).unwrap(),
            "piper",
        ),
        (
            "voice.tts.backend",
            serde_json::to_value(TtsBackendChoice::Espeak).unwrap(),
            "espeak-ng",
        ),
        (
            "voice.stt.backend",
            serde_json::to_value(SttBackendChoice::WhisperCpp).unwrap(),
            "whisper-cpp",
        ),
        (
            "voice.stt.backend",
            serde_json::to_value(SttBackendChoice::MlxWhisper).unwrap(),
            "mlx-whisper",
        ),
    ] {
        assert_eq!(recipe_for(path, choice.as_str().unwrap()), Some(id));
    }
    for (path, choice) in [
        ("voice.tts.backend", "auto"),
        ("voice.stt.backend", "openai"),
        ("voice.stt.backend", "piper"),
        ("voice.tts.backend", "espeak-ng"),
        ("voice.stt.backend", "whisper_cpp"),
        ("unrelated", "piper"),
    ] {
        assert_eq!(recipe_for(path, choice), None);
    }
}

#[test]
fn piper_requires_nonempty_model_and_matching_valid_sidecar() {
    let tmp = tempfile::tempdir().unwrap();
    let model = tmp.path().join("custom.onnx");
    assert!(!piper_model_ready(&model));
    std::fs::write(&model, b"model").unwrap();
    assert!(!piper_model_ready(&model));
    for json in [
        "",
        "not json",
        "{}",
        r#"{"audio":{"sample_rate":0},"phoneme_id_map":{}}"#,
    ] {
        std::fs::write(model.with_added_extension("json"), json).unwrap();
        assert!(!piper_model_ready(&model), "{json}");
    }
    std::fs::write(
        model.with_added_extension("json"),
        r#"{"audio":{"sample_rate":22050},"phoneme_id_map":{"a":[1]}}"#,
    )
    .unwrap();
    assert!(piper_model_ready(&model));
    std::fs::write(&model, b"").unwrap();
    assert!(!piper_model_ready(&model));
}

#[cfg(unix)]
fn executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // A ready backend must not run anything, even a health probe or installer.
    std::fs::write(path, "#!/bin/sh\nexit 42\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn ready_custom_backends_do_not_install_or_change_settings() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let program = home.path().join("custom-program");
    executable(&program);
    let model = home.path().join("custom.onnx");
    std::fs::write(&model, b"custom model").unwrap();
    std::fs::write(
        model.with_added_extension("json"),
        r#"{"audio":{"sample_rate":22050},"phoneme_id_map":{}}"#,
    )
    .unwrap();
    let mut config = Config {
        user_dir: home.path().to_owned(),
        ..Config::default()
    };
    config.voice.tts.piper_program = program.clone();
    config.voice.tts.piper_model = Some(model.clone());
    config.voice.tts.espeak_program = program.clone();
    config.voice.stt.whisper_cpp_program = program;
    config.voice.stt.whisper_cpp_model = Some(model);
    let before = config.voice.clone();
    for (path, value) in [
        ("voice.tts.backend", "piper"),
        ("voice.tts.backend", "espeak"),
        ("voice.stt.backend", "whisper-cpp"),
    ] {
        let changes = prepare(
            &layout,
            &config,
            path,
            value,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        assert!(changes.is_empty());
        assert_eq!(config.voice, before);
        assert!(!layout.config_files()[0].exists());
    }
}

#[cfg(unix)]
#[test]
fn inline_setup_rejects_unselected_backends_before_installing() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let changes = [
        ("voice.tts.backend", "espeak"),
        ("voice.tts.espeak_program", "missing-test-espeak"),
        ("voice.stt.backend", "openai"),
    ]
    .map(|(path, value)| Change::Set {
        path: path.into(),
        value: value.into(),
    });
    settings_store::save_config_checked(
        &layout,
        Scope::Project,
        &changes,
        &toml::Table::new(),
        |_| Ok(()),
    )
    .unwrap();
    let check = |kind, choice| desktop_setup(&layout, kind, choice, &mut |_| panic!());
    let report = check("speaker", None).unwrap();
    assert!(!report["ready"].as_bool().unwrap());
    assert!(
        report["options"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["id"] == "espeak")
    );
    for (kind, choice) in [
        ("speaker", "piper:mei"),
        ("speaker", "kokoro"),
        ("microphone", "whisper-cpp"),
        ("microphone", "mlx-whisper"),
    ] {
        assert!(
            check(kind, Some(choice))
                .unwrap_err()
                .to_string()
                .contains("selection changed")
        );
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn inline_setup_preserves_mlx_for_wake_standby() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let program = home.path().join("mlx_whisper");
    executable(&program);
    let model = home.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let changes = [
        ("voice.stt.backend", "mlx-whisper".to_owned()),
        (
            "voice.stt.mlx_whisper_program",
            program.display().to_string(),
        ),
        ("voice.stt.mlx_whisper_model", model.display().to_string()),
    ]
    .map(|(path, value)| Change::Set {
        path: path.into(),
        value: value.into(),
    });
    let overlay = toml::Table::new();
    settings_store::save_config_checked(&layout, Scope::Project, &changes, &overlay, |_| Ok(()))
        .unwrap();
    let check = |choice| desktop_setup(&layout, "microphone", choice, &mut |_| panic!());
    assert_eq!(
        check(None).unwrap(),
        serde_json::json!({"ready":false,
        "options":[{"id":"mlx-whisper","label":"Set up MLX Whisper"}]})
    );
    assert!(check(Some("whisper-cpp")).is_err());
    let mut env = VoiceEnv::from_config(&settings_store::load_config(&layout, &overlay).unwrap());
    env.voice.stt.enabled = true;
    let mut standby = crate::voice::live::start(&env, None, None).unwrap();
    assert!(standby.require_local_standby().is_err());
    std::fs::write(model.join("config.json"), br#"{"n_mels":80}"#).unwrap();
    std::fs::write(model.join("weights.npz"), b"weights").unwrap();
    assert_eq!(check(None).unwrap()["options"][0]["id"], "enable");
    assert_eq!(check(Some("enable")).unwrap()["ready"], true);
    let saved = settings_store::load_config(&layout, &overlay).unwrap();
    assert_eq!(saved.voice.stt.backend, SttBackendChoice::MlxWhisper);
    let mut live = crate::voice::live::start(&VoiceEnv::from_config(&saved), None, None).unwrap();
    live.require_local_standby().unwrap();
}

#[cfg(unix)]
#[test]
fn inline_setup_checks_without_writing_and_can_enable_only_dictation() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let program = home.path().join("whisper");
    let model = home.path().join("model.bin");
    executable(&program);
    std::fs::write(&model, b"model").unwrap();
    let overlay = toml::Table::new();
    let changes: Vec<_> = [
        ("voice.stt.backend", "whisper-cpp".into()),
        (
            "voice.stt.whisper_cpp_program",
            program.display().to_string(),
        ),
        ("voice.stt.whisper_cpp_model", model.display().to_string()),
    ]
    .into_iter()
    .map(|(path, value)| Change::Set {
        path: path.into(),
        value: value.into(),
    })
    .collect();
    settings_store::save_config_checked(&layout, Scope::Project, &changes, &overlay, |_| Ok(()))
        .unwrap();
    let file = &layout.config_files()[1];
    let before = std::fs::read(file).unwrap();
    let no_install = &mut |_: &str| panic!("enable-only must not install anything");
    let report = desktop_setup(&layout, "microphone", None, no_install).unwrap();
    assert_eq!(
        desktop_setup(&layout, "wake", None, no_install).unwrap(),
        report
    );
    assert_eq!(
        report,
        serde_json::json!({"ready":false,"options":[{"id":"enable","label":"Enable dictation"}]})
    );
    assert!(desktop_setup(&layout, "speaker", Some("enable"), no_install).is_err());
    assert_eq!(std::fs::read(file).unwrap(), before);
    let old = settings_store::load_config(&layout, &overlay).unwrap();
    let enabled = desktop_setup(&layout, "microphone", Some("enable"), no_install).unwrap();
    assert_eq!(enabled, serde_json::json!({"ready":true,"options":[]}));
    let new = settings_store::load_config(&layout, &overlay).unwrap();
    assert!(new.voice.stt.enabled);
    assert_eq!(new.voice.tts, old.voice.tts);
    assert_eq!(new.voice.stt.whisper_cpp_model, Some(model));
    assert_eq!(
        desktop_setup(&layout, "wake", None, no_install).unwrap(),
        enabled
    );
}

#[test]
fn wake_setup_rejects_remote_only_dictation_without_writing() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let file = &layout.config_files()[0];
    let before = "[voice.stt]\nbackend = 'openai'\nenabled = true\n";
    std::fs::write(file, before).unwrap();
    let no_install = &mut |_: &str| panic!("must not install anything");
    let report = desktop_setup(&layout, "wake", None, no_install).unwrap();
    assert_eq!(report["ready"], false);
    assert_eq!(report["options"], serde_json::json!([]));
    assert!(desktop_setup(&layout, "wake", Some("enable"), no_install).is_err());
    assert_eq!(std::fs::read_to_string(file).unwrap(), before);
}

#[test]
fn cancellation_and_missing_custom_program_fail_without_writing_settings() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let mut config = Config::default();
    config.voice.tts.espeak_program = home.path().join("missing-custom-espeak");
    for cancelled in [true, false] {
        let error = prepare(
            &layout,
            &config,
            "voice.tts.backend",
            "espeak",
            &AtomicBool::new(cancelled),
            &mut |_| {},
        )
        .err()
        .expect("preparation should fail");
        assert!(
            error.to_string().contains(if cancelled {
                "cancelled"
            } else {
                "configured executable"
            }),
            "{error}"
        );
        assert!(!layout.config_files()[0].exists());
        assert!(!config.voice.stt.enabled);
        assert_eq!(config.voice.tts.backend, TtsBackendChoice::Auto);
    }
}

#[cfg(unix)]
#[test]
fn incomplete_custom_piper_model_fails_instead_of_replacing_it() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let program = home.path().join("piper");
    executable(&program);
    let model = home.path().join("custom.onnx");
    std::fs::write(&model, b"keep me").unwrap();
    let mut config = Config::default();
    config.voice.tts.piper_program = program;
    config.voice.tts.piper_model = Some(model.clone());
    let error = prepare(
        &layout,
        &config,
        "voice.tts.backend",
        "piper",
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .err()
    .expect("incomplete custom model should fail");
    assert!(error.to_string().contains("matching .onnx.json"), "{error}");
    assert_eq!(std::fs::read(&model).unwrap(), b"keep me");
    assert!(!layout.config_files()[0].exists());
}

#[cfg(unix)]
#[test]
fn preparing_selected_piper_model_returns_changes_for_caller_selected_scope() {
    let setup = PiperSetup {
        download: fake_download,
        ..PIPER_SETUP
    };
    for scope in [Scope::Global, Scope::Project] {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
        let program = home.path().join("piper");
        fake_piper(&program, 0);
        let mut config = Config {
            user_dir: home.path().to_owned(),
            ..Config::default()
        };
        config.voice.tts.piper_program = program.clone();
        let mut changes = prepare_piper(
            &layout,
            &config,
            Some(&PIPER_VOICES[0]),
            &AtomicBool::new(false),
            &mut |_| {},
            &setup,
        )
        .unwrap();
        changes.push(Change::Set {
            path: "voice.tts.piper_program".into(),
            value: program.display().to_string().into(),
        });
        // Setup does not return a replacement for an explicitly supplied program.
        assert_eq!(changes.len(), 2);
        assert!(layout.config_files().iter().all(|path| !path.exists()));
        settings_store::save_config(&layout, scope, &changes).unwrap();
        let fresh = settings_store::load_config(&layout, &toml::Table::new()).unwrap();
        assert_eq!(fresh.voice.tts.piper_program, program);
        assert_eq!(fresh.voice.tts.backend, TtsBackendChoice::Auto);
        assert!(!fresh.voice.stt.enabled);
        ready(&fresh, "voice.tts.backend", "piper").unwrap();
        assert_eq!(layout.config_files()[0].exists(), scope == Scope::Global);
        assert_eq!(layout.config_files()[1].exists(), scope == Scope::Project);
        assert_eq!(
            fresh.voice.tts.piper_model,
            Some(PIPER_VOICES[0].model(&layout.user_dir))
        );
    }
}

#[cfg(unix)]
#[test]
fn backend_python_follows_entry_point_symlink_and_fails_closed_without_interpreter() {
    use std::os::unix::fs::symlink;
    // Canonical root: macOS temp dirs live behind the /var -> /private/var symlink.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let bin = root.join("venv/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let program = bin.join("piper");
    executable(&program);
    let link = root.join("exposed-piper");
    symlink(&program, &link).unwrap();
    assert!(adjacent_python(&link).is_err());
    let python = bin.join("python3");
    executable(&python);
    assert_eq!(adjacent_python(&link).unwrap(), python);
}

#[test]
fn mlx_readiness_requires_complete_local_or_current_cached_model() {
    let cache = tempfile::tempdir().unwrap();
    let repo = cache.path().join("models--owner--whisper");
    let snapshot = repo.join("snapshots/abc123");
    std::fs::create_dir_all(&snapshot).unwrap();
    std::fs::create_dir_all(repo.join("refs")).unwrap();
    assert!(!mlx_model_ready("owner/whisper", Some(cache.path())));
    std::fs::write(repo.join("refs/main"), "abc123\n").unwrap();
    std::fs::write(snapshot.join("config.json"), r#"{"n_mels":128}"#).unwrap();
    assert!(!mlx_model_ready("owner/whisper", Some(cache.path())));
    for weight in ["model.safetensors", "weights.safetensors", "weights.npz"] {
        let path = snapshot.join(weight);
        std::fs::write(&path, b"").unwrap();
        assert!(!mlx_model_ready("owner/whisper", Some(cache.path())));
        std::fs::write(&path, b"weights").unwrap();
        assert!(mlx_model_ready("owner/whisper", Some(cache.path())));
        assert!(mlx_model_ready(snapshot.to_str().unwrap(), None));
        std::fs::remove_file(path).unwrap();
    }
    std::fs::write(snapshot.join("weights.npz"), b"weights").unwrap();
    for revision in ["", "../../abc123", "missing", "def456"] {
        std::fs::write(repo.join("refs/main"), revision).unwrap();
        assert!(!mlx_model_ready("owner/whisper", Some(cache.path())));
    }
    assert!(!mlx_model_ready("../whisper", Some(cache.path())));
}

#[cfg(unix)]
#[test]
fn failed_or_cancelled_piper_preparation_never_writes_settings() {
    for (download, load_fails, cancel_on_load) in [
        (offline_download as Download, false, false),
        (fake_download, true, false),
        (fake_download, false, true),
    ] {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
        let program = home.path().join("piper");
        fake_piper(&program, if load_fails { 23 } else { 0 });
        let mut config = Config::default();
        config.voice.tts.piper_program = program;
        let cancel = AtomicBool::new(false);
        let result = prepare_piper(
            &layout,
            &config,
            Some(&PIPER_VOICES[0]),
            &cancel,
            &mut |line| {
                if cancel_on_load && line == "Testing Piper speech" {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &PiperSetup {
                download,
                ..PIPER_SETUP
            },
        );
        assert!(result.is_err());
        if !load_fails && !cancel_on_load {
            assert!(
                result
                    .err()
                    .expect("offline download must fail")
                    .to_string()
                    .contains("internet connection")
            );
        }
        let model = PIPER_VOICES[0].model(home.path());
        assert!(!model.exists());
        assert!(!model.with_added_extension("json").exists());
        assert!(layout.config_files().iter().all(|path| !path.exists()));
        assert_eq!(config.voice.tts.backend, TtsBackendChoice::Auto);
        assert!(!config.voice.stt.enabled);
    }
}

#[cfg(unix)]
#[test]
fn blocked_kokoro_offers_piper_without_switching_until_confirmed() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let program = home.path().join("piper");
    fake_piper(&program, 0);
    let changes = [
        Change::Set {
            path: "voice.tts.backend".into(),
            value: "kokoro".into(),
        },
        Change::Set {
            path: "voice.tts.piper_program".into(),
            value: program.display().to_string().into(),
        },
    ];
    settings_store::save_config(&layout, Scope::Project, &changes).unwrap();
    let backend = || {
        settings_store::load_config(&layout, &toml::Table::new())
            .unwrap()
            .voice
            .tts
            .backend
    };
    let setup = PiperSetup {
        blocker: |recipe, _| (recipe.id == "kokoro").then(|| "Unsupported".into()),
        download: fake_download,
        ..PIPER_SETUP
    };
    let check = |choice| desktop_setup_with(&layout, "speaker", choice, &mut |_| {}, &setup);
    let report = check(None).unwrap();
    assert_eq!(report["ready"], false);
    assert_eq!(report["options"][0]["id"], "piper:jarvis", "{report}");
    assert_eq!(backend(), TtsBackendChoice::Kokoro);
    assert!(check(Some("kokoro")).is_err());
    assert_eq!(check(Some("piper:jarvis")).unwrap()["ready"], true);
    assert_eq!(backend(), TtsBackendChoice::Piper);
}

#[cfg(unix)]
#[test]
fn desktop_piper_download_preserves_existing_paths_and_checks_before_writing() {
    use std::fs;
    let setup = PiperSetup {
        download: fake_download,
        ..PIPER_SETUP
    };

    for configured in [None, Some(true), Some(false)] {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
        // Managed paths use the resolved user directory; explicit paths keep their spelling.
        let selected = PIPER_VOICES[4].model(&layout.user_dir);
        let legacy = tts::legacy_piper_model(&layout.user_dir);
        let custom = project.path().join("custom.onnx");
        let program = home.path().join("piper");
        fake_piper(&program, 0);
        let mut changes = vec![
            Change::Set {
                path: "voice.tts.backend".into(),
                value: "piper".into(),
            },
            Change::Set {
                path: "voice.tts.piper_program".into(),
                value: program.display().to_string().into(),
            },
        ];
        if let Some(managed) = configured {
            let path = if managed { &legacy } else { &custom };
            changes.push(Change::Set {
                path: "voice.tts.piper_model".into(),
                value: path.display().to_string().into(),
            });
        }
        settings_store::save_config(&layout, Scope::Project, &changes).unwrap();
        let file = &layout.config_files()[1];
        let before = fs::read(file).unwrap();
        let report =
            desktop_setup(&layout, "speaker", None, &mut |_| panic!("read-only check")).unwrap();
        assert_eq!(fs::read(file).unwrap(), before);
        assert!(!selected.exists());
        if configured == Some(false) {
            assert_eq!(report["problem"], tts::PIPER_CUSTOM_VOICE_MISSING);
            assert_eq!(report["options"], serde_json::json!([]));
            assert!(
                desktop_setup_with(
                    &layout,
                    "speaker",
                    Some("piper:mei"),
                    &mut |_| panic!("custom path must not be changed"),
                    &setup
                )
                .is_err()
            );
            assert_eq!(fs::read(file).unwrap(), before);
            assert!(!selected.exists());
        } else {
            assert_eq!(report["problem"], tts::PIPER_NEEDS_VOICE);
            let labels: Vec<_> = report["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|option| option["label"].as_str().unwrap())
                .collect();
            assert_eq!(labels, ["Jarvis", "Hfc Male", "Ryan", "Cori", "Mei"]);
            assert!(
                desktop_setup_with(&layout, "speaker", Some("piper"), &mut |_| {}, &setup).is_err()
            );
            assert!(
                desktop_setup_with(
                    &layout,
                    "speaker",
                    Some("piper:unknown"),
                    &mut |_| {},
                    &setup
                )
                .is_err()
            );
            assert_eq!(fs::read(file).unwrap(), before);
            assert_eq!(
                desktop_setup_with(&layout, "speaker", Some("piper:mei"), &mut |_| {}, &setup)
                    .unwrap()["ready"],
                true
            );
            let saved = settings_store::load_config(&layout, &toml::Table::new()).unwrap();
            assert_eq!(saved.voice.tts.piper_model.as_ref(), Some(&selected));
            assert_eq!(saved.voice.tts.piper_program, program);
            assert!(!saved.voice.stt.enabled);
            assert!(piper_model_ready(&selected));
            let ready =
                desktop_setup(&layout, "speaker", None, &mut |_| panic!("already ready")).unwrap();
            assert_eq!(ready["ready"], true);
            assert_eq!(ready["options"].as_array().unwrap().len(), 5);
            assert_eq!(ready["options"][4]["installed"], true);
            assert_eq!(ready["options"][4]["selected"], true);
            assert_eq!(ready["options"][2]["installed"], false);
            desktop_setup_with(&layout, "speaker", Some("piper:ryan"), &mut |_| {}, &setup)
                .unwrap();
            let switched = settings_store::load_config(&layout, &toml::Table::new()).unwrap();
            assert_eq!(
                switched.voice.tts.piper_model,
                Some(PIPER_VOICES[2].model(&layout.user_dir))
            );
            assert!(
                piper_model_ready(&selected),
                "selection does not delete cached voices"
            );
            let reopened = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
            let check = || desktop_setup(&reopened, "speaker", None, &mut |_| panic!()).unwrap();
            let options = &check()["options"];
            assert_eq!(options[4]["installed"], true);
            assert_eq!(options[4]["selected"], false);
            assert_eq!(options[2]["selected"], true);
            let offline = PiperSetup {
                download: offline_download,
                ..PIPER_SETUP
            };
            desktop_setup_with(
                &reopened,
                "speaker",
                Some("piper:mei"),
                &mut |_| {},
                &offline,
            )
            .expect("switching to a cached voice must work offline");
            assert_eq!(check()["options"][4]["selected"], true);
            fs::remove_file(selected.with_added_extension("json")).unwrap();
            assert_eq!(check()["options"][4]["installed"], false);
            assert_eq!(check()["options"][4]["selected"], false);
        }
    }
}

fn fake_download(
    _: &PiperVoice,
    model: &Path,
    _: &AtomicBool,
    _: &mut dyn FnMut(&str),
) -> Result<()> {
    std::fs::write(model, b"fake model")?;
    std::fs::write(
        model.with_added_extension("json"),
        r#"{"audio":{"sample_rate":22050},"phoneme_id_map":{}}"#,
    )?;
    Ok(())
}

fn offline_download(
    _: &PiperVoice,
    model: &Path,
    _: &AtomicBool,
    _: &mut dyn FnMut(&str),
) -> Result<()> {
    std::fs::write(model, b"part of model")?;
    anyhow::bail!(
        "Could not download the Piper voice. Check your internet connection and try again."
    );
}

#[cfg(unix)]
fn fake_piper(program: &Path, status: u8) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(program, format!("#!/bin/sh\nset -eu\ntest \"$1\" = --model && test -s \"$2\" && test -s \"$2.json\"\ntest \"$3\" = --output_file\nread -r text\ntest \"$text\" = 'Piper is ready.'\nprintf 'RIFF1234WAVE1234567890123456789012345678901234567890' > \"$4\"\nexit {status}\n")).unwrap();
    std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
#[test]
fn desktop_piper_fresh_machine_installs_then_downloads_and_saves_only_on_success() {
    fn install(
        id: &str,
        env: &deps::Env,
        _: &AtomicBool,
        _: &mut dyn FnMut(&str),
    ) -> Result<PathBuf> {
        assert_eq!(id, "piper");
        assert!(!PIPER_VOICES[0].model(&env.user_dir).exists());
        let program = env.user_dir.join("fake-piper");
        fake_piper(&program, 0);
        Ok(program)
    }
    for offline in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
        let setup = PiperSetup {
            locate: |_| None,
            install,
            blocker: deps::plan::setup_blocker,
            download: if offline {
                offline_download
            } else {
                fake_download
            },
        };
        let result = desktop_setup_with(
            &layout,
            "speaker",
            Some("piper:jarvis"),
            &mut |_| {},
            &setup,
        );
        let model = PIPER_VOICES[0].model(&layout.user_dir);
        if offline {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("internet connection")
            );
            assert!(layout.config_files().iter().all(|path| !path.exists()));
            assert_eq!(
                std::fs::read_dir(model.parent().unwrap()).unwrap().count(),
                1,
                "only setup.lock may remain"
            );
            assert!(!model.exists() && !model.with_added_extension("json").exists());
        } else {
            assert_eq!(result.unwrap()["ready"], true);
            let saved = settings_store::load_config(&layout, &toml::Table::new()).unwrap();
            assert_eq!(saved.voice.tts.backend, TtsBackendChoice::Piper);
            assert_eq!(
                saved.voice.tts.piper_program,
                layout.user_dir.join("fake-piper")
            );
            assert_eq!(saved.voice.tts.piper_model.as_ref(), Some(&model));
            assert!(piper_model_ready(&model));
            assert!(!saved.voice.stt.enabled);
        }
    }
}
