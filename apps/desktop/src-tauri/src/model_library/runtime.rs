//! User-confirmed on-select download/setup for every local inference runtime Dial supports.
//! Delegates recipe-backed runtimes and Muse weights to `dial doctor --fix <id>`, Atomic Engine
//! to its verified Metal build, and `ik-llama` to a private build under `~/.dial/tools/ik-llama`.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::AtomicBool},
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// Metadata for a Desktop-installable local runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RuntimeSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub recipe_id: &'static str,
    pub env_var: &'static str,
}

const SPECS: &[RuntimeSpec] = &[
    RuntimeSpec {
        id: "mlx",
        label: "MLX",
        recipe_id: "mlx-runtime",
        env_var: "",
    },
    RuntimeSpec {
        id: "mlx-serve",
        label: "MLX-Serve",
        recipe_id: "mlx-serve",
        env_var: "DIAL_MLX_SERVE",
    },
    RuntimeSpec {
        id: "sd-cpp",
        label: "stable-diffusion.cpp",
        recipe_id: "sd-cpp",
        env_var: "DIAL_SD_SERVER",
    },
    RuntimeSpec {
        id: "vllm-mlx",
        label: "vLLM-MLX",
        recipe_id: "vllm-mlx",
        env_var: "DIAL_VLLM_MLX_SERVER",
    },
    RuntimeSpec {
        id: "llama-cpp",
        label: "llama.cpp",
        recipe_id: "llama-cpp",
        env_var: "DIAL_LLAMA_SERVER",
    },
    RuntimeSpec {
        id: "atomic",
        label: "Atomic Engine",
        recipe_id: "atomic-engine",
        env_var: "DIAL_ATOMIC_SERVER",
    },
    RuntimeSpec {
        id: "ik-llama",
        label: "ik_llama.cpp",
        recipe_id: "ik-llama",
        env_var: "DIAL_IK_LLAMA_SERVER",
    },
    RuntimeSpec {
        id: "mistral-rs",
        label: "mistral.rs",
        recipe_id: "mistral-rs",
        env_var: "DIAL_MISTRALRS_SERVER",
    },
    RuntimeSpec {
        id: "vllm",
        label: "vLLM",
        recipe_id: "vllm",
        env_var: "DIAL_VLLM_SERVER",
    },
    RuntimeSpec {
        id: "sglang",
        label: "SGLang",
        recipe_id: "sglang",
        env_var: "DIAL_SGLANG_SERVER",
    },
    RuntimeSpec {
        id: "exl3",
        label: "ExLlamaV3",
        recipe_id: "exl3",
        env_var: "DIAL_EXL3_SERVER",
    },
    RuntimeSpec {
        id: "muse-inference",
        label: "Muse Inference",
        recipe_id: "muse-inference",
        env_var: "DIAL_MUSE_INFERENCE",
    },
    RuntimeSpec {
        id: "muse-glimmer",
        label: "Muse Glimmer 1.5",
        recipe_id: "muse-glimmer",
        env_var: "",
    },
];

pub(crate) fn spec(runtime: &str) -> Option<RuntimeSpec> {
    SPECS.iter().copied().find(|s| s.id == runtime)
}

/// Returns `true` if the preview describes an automatic install (`Method:` line present) or
/// `false` when it is manual-only on this host.
pub(crate) fn preview_is_automatic(preview: &str) -> bool {
    preview
        .lines()
        .any(|line| line.trim_start().starts_with("Method:"))
}

/// Both private builds run only after approval, in the locked staging directory.
pub(super) fn build_server(
    work: &Path,
    script: &str,
    name: &str,
    progress: crate::updates::Progress,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", script])
        .env_clear()
        .env("HOME", work)
        .env(
            "PATH",
            "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        )
        .current_dir(work);
    // The whole build shares one process group and a temporary folder, so stopping it is clean.
    let result = crate::updates::run_install(
        &mut command,
        std::time::Duration::MAX,
        progress,
        Some(cancel),
    )
    .map_err(|error| {
        if error == crate::setups::STOPPED {
            crate::setups::CANCELLED.into()
        } else {
            error
        }
    })?;
    if !result.success {
        let start = result.stderr.len().saturating_sub(2048);
        let tail = String::from_utf8_lossy(&result.stderr.as_bytes()[start..]);
        return Err(format!("Could not build {name}: {}", tail.trim()));
    }
    Ok(())
}

async fn setup_ik_llama(
    app: tauri::AppHandle,
    progress: crate::updates::Progress,
    cancel: Arc<AtomicBool>,
) -> Result<bool, String> {
    if cfg!(windows) {
        return Err(
            "Automatic ik_llama.cpp builds are supported on macOS and Linux. Build https://github.com/ikawrakow/ik_llama.cpp and set DIAL_IK_LLAMA_SERVER."
                .into(),
        );
    }
    tauri::async_runtime::spawn_blocking(move || {
        let home = crate::attachments::media::dial_home().ok_or("Cannot locate Dial's private tools directory")?;
        let root = home.join("tools/ik-llama");
        let binary = root.join("ik-llama-server");
        if crate::launcher::is_executable(&binary) {
            return Ok(true);
        }
        if !app
            .dialog()
            .message(
                "Clone ik_llama.cpp from GitHub and build ik-llama-server into Dial's private tools folder (~/.dial/tools/ik-llama)? Requires git, CMake, and a C/C++ compiler. This can take a few minutes. No model weights are downloaded.",
            )
            .title("Build ik_llama.cpp?")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Download & build".into(),
                "Cancel".into(),
            ))
            .blocking_show()
        {
            return Ok(false);
        }
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("setup.lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock()
            .map_err(|_| "ik_llama.cpp setup is already running in another window")?;
        if crate::launcher::is_executable(&binary) {
            return Ok(true);
        }
        let work = tempfile::tempdir_in(&root).map_err(|e| e.to_string())?;
        build_server(
            work.path(),
            include_str!("build-ik-llama.sh"),
            "ik_llama.cpp",
            progress,
            &cancel,
        )?;
        fs::rename(work.path().join("build/bin/llama-server"), binary)
            .map_err(|e| e.to_string())?;
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ensure `runtime` is installed locally, prompting the user with an explicit confirmation dialog
/// showing the exact download/install plan before changing disk. Returns `Ok(true)` when the
/// runtime is ready to use, `Ok(false)` when the user declined. Setting `cancel` stops the setup.
pub(super) async fn setup(
    app: tauri::AppHandle,
    program: PathBuf,
    cwd: Option<PathBuf>,
    runtime: String,
    progress: crate::updates::Progress,
    cancel: Arc<AtomicBool>,
) -> Result<bool, String> {
    if runtime == "auto" {
        return Ok(true);
    }
    let Some(spec) = spec(&runtime) else {
        return Err(format!("Unknown local inference runtime `{runtime}`"));
    };
    // Ask the selected engine before offering even Desktop-only builds. File existence does
    // not establish compatibility, and the engine can also use a system installation.
    let preview = {
        let program = program.clone();
        let cwd = cwd.clone();
        let recipe_id = spec.recipe_id;
        tauri::async_runtime::spawn_blocking(move || {
            crate::engine_cli::doctor_fix(&program, cwd.as_deref(), recipe_id, false, None, None)
        })
        .await
        .map_err(|e| e.to_string())??
    };
    if preview.contains("is already set up.") {
        return Ok(true);
    }
    if !spec.env_var.is_empty() && env::var_os(spec.env_var).is_some_and(|path| !path.is_empty()) {
        return Err(format!(
            "Check the configured {} before setting up {}",
            spec.env_var, spec.label
        ));
    }
    if spec.id == "atomic" {
        return super::atomic::setup(app, progress, cancel).await;
    }
    if spec.id == "ik-llama" {
        return setup_ik_llama(app, progress, cancel).await;
    }
    if !preview_is_automatic(&preview) {
        return Err(format!(
            "{} cannot be downloaded automatically on this system:\n{}",
            spec.label,
            preview.trim()
        ));
    }
    let label = spec.label;
    let notice = if spec.id == "muse-glimmer" {
        "This downloads model weights for Muse Inference. Your current model stays selected."
    } else {
        "No model weights are downloaded and your existing runtimes stay unchanged."
    };
    let body = format!(
        "{label} is not installed yet. Download and set it up now?\n\n{}\n\n{notice}",
        preview.trim()
    );
    let confirmed = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .message(body)
            .title(format!("Download {label}?"))
            .buttons(MessageDialogButtons::OkCancelCustom(
                format!("Download {label}"),
                "Cancel".into(),
            ))
            .blocking_show()
    })
    .await
    .map_err(|e| e.to_string())?;
    if !confirmed {
        return Ok(false);
    }
    let recipe_id = spec.recipe_id;
    tauri::async_runtime::spawn_blocking(move || {
        crate::engine_cli::doctor_fix(
            &program,
            cwd.as_deref(),
            recipe_id,
            true,
            progress,
            Some(&cancel),
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_covers_every_supported_local_runtime() {
        for id in [
            "mlx",
            "mlx-serve",
            "sd-cpp",
            "vllm-mlx",
            "llama-cpp",
            "atomic",
            "ik-llama",
            "mistral-rs",
            "vllm",
            "sglang",
            "exl3",
            "muse-inference",
            "muse-glimmer",
        ] {
            let s = spec(id).unwrap_or_else(|| panic!("missing RuntimeSpec for {id}"));
            assert_eq!(s.id, id);
            assert!(!s.label.is_empty());
            assert!(!s.recipe_id.is_empty());
        }
        assert!(spec("unknown-runtime").is_none());
    }

    #[test]
    fn preview_is_automatic_detects_method_lines() {
        assert!(preview_is_automatic(
            "MLX-Serve:\nMethod: direct download\nInstalls into: /x\nConfirm with: /setup mlx-serve yes"
        ));
        assert!(!preview_is_automatic(
            "mistral.rs:\ninstall mistralrs-server via cargo install"
        ));
    }

    #[test]
    fn engine_choice_deserializes_with_and_without_installed_map() {
        let legacy: crate::model::EngineChoice = serde_json::from_value(serde_json::json!({
            "selected": "auto",
            "choices": ["auto", "llama-cpp"],
            "setting": "local_model_engines.abc"
        }))
        .unwrap();
        assert_eq!(legacy.default, None);
        assert!(legacy.installed.is_empty());

        let full: crate::model::EngineChoice = serde_json::from_value(serde_json::json!({
            "selected": "auto",
            "choices": ["auto", "mlx", "mlx-serve", "vllm-mlx", "mistral-rs"],
            "setting": "local_model_engines.def",
            "default": "mlx",
            "installed": { "mlx": true, "mlx-serve": false, "vllm-mlx": false, "mistral-rs": false }
        }))
        .unwrap();
        assert_eq!(full.default.as_deref(), Some("mlx"));
        assert_eq!(full.installed.get("mlx"), Some(&true));
        assert_eq!(full.installed.get("mlx-serve"), Some(&false));
    }
}
