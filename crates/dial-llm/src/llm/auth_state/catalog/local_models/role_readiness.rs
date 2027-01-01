//! Filesystem-only preflight for checkpoints. Readiness from a verified loader and declared
//! operation is labelled separately from successful inference.

use super::{
    can_run_mlx_embedding, chat_template, config_uses_mlx_vlm, local_weights_present,
    python_package, read_json, snapshot,
};
use crate::config::types::Config;
use crate::llm::catalog::readiness::{Evidence, Readiness, ReadinessState, Role, RoleReadiness};
use crate::llm::catalog::{ModelEntry, ModelKind};
use crate::llm::{
    local_format::{self, LocalFormat},
    local_runtime::{GgufLoader, LocalEngine},
    server::image,
};
use std::path::Path;

/// Inspect the installed checkpoint and the runtime selected for it; never launch a process or
/// load weights here. An explicit operation probe can confirm or supersede declared readiness.
pub fn local_checkpoint_readiness(config: &Config, entry: &ModelEntry) -> RoleReadiness {
    if entry.selection.provider != "mlx" || entry.selection.base_url.is_some() {
        return RoleReadiness::new();
    }
    let path = Path::new(&entry.selection.model);
    let format = entry.metadata.format.or_else(|| local_format::detect(path));
    match entry.metadata.kind {
        ModelKind::Embedding => [(Role::Embedding, embedding(config, path, format))].into(),
        ModelKind::Image => [(Role::Image, image_checkpoint(path))].into(),
        ModelKind::Chat => [(Role::Chat, chat(config, entry, path, format))].into(),
        ModelKind::Unknown => {
            let mut roles = RoleReadiness::from([(Role::Chat, chat(config, entry, path, format))]);
            // In the absence of structured operation evidence we cannot rule out another role,
            // but cannot use the historical `supports_chat` fallback as proof of readiness.
            if entry.metadata.gguf_engines == Default::default() && chat_template(path).is_none() {
                for role in [Role::Image, Role::Embedding] {
                    roles.insert(role, unknown_kind());
                }
            }
            roles
        }
        ModelKind::Audio | ModelKind::Rerank => RoleReadiness::new(),
    }
}

fn missing(code: &str, detail: impl Into<String>) -> Readiness {
    Readiness::new(ReadinessState::NeedsSetup, Evidence::Runtime).reason(code, detail)
}

fn unknown_kind() -> Readiness {
    Readiness::new(ReadinessState::Unverified, Evidence::Metadata).reason(
        "checkpoint_operation_unknown",
        "The checkpoint metadata does not establish support for this operation.",
    )
}

fn probe_required(evidence: Evidence, detail: impl Into<String>) -> Readiness {
    Readiness::new(ReadinessState::Unverified, evidence).reason("probe_required", detail)
}

fn declared_ready() -> Readiness {
    Readiness::new(ReadinessState::Ready, Evidence::Declared)
}

fn managed_python_venv(config: &Config) -> Option<std::path::PathBuf> {
    let venv = crate::config::paths::python_dir(&config.user_dir).join(".venv");
    config.python.starts_with(&venv).then_some(venv)
}

fn python_present(config: &Config) -> bool {
    crate::platform::fs::find_program(&config.python, std::env::var_os("PATH").as_deref()).is_some()
}

fn embedding(config: &Config, path: &Path, format: Option<LocalFormat>) -> Readiness {
    if format == Some(LocalFormat::Gguf) {
        return missing(
            "gguf_embedding_runner_missing",
            "Dial's GGUF runner serves chat, not embeddings. Serve this checkpoint through an embeddings endpoint, or select a supported MLX embedding checkpoint.",
        );
    }
    if snapshot(path).is_none() {
        return missing(
            "checkpoint_incomplete",
            "The embedding checkpoint is missing weights or configuration.",
        );
    }
    if !can_run_mlx_embedding(path) {
        return missing(
            "embedding_loader_unavailable",
            "Dial's MLX embedding adapter does not support this checkpoint on this platform. Serve it through an embeddings endpoint instead.",
        );
    }
    if !python_present(config) {
        return missing(
            "embedding_runtime_missing",
            "Install Dial's MLX runtime with /setup mlx-runtime, or configure a Python environment with MLX-VLM.",
        );
    }
    if let Some(venv) = managed_python_venv(config) {
        if python_package(&venv, "mlx_vlm").is_some_and(|package| {
            package.join("embedding_loader.py").is_file()
                && (package.join("server.py").is_file()
                    || package.join("server/__init__.py").is_file())
        }) {
            return declared_ready();
        }
        return missing(
            "embedding_runtime_missing",
            "Dial's Python environment does not contain the MLX-VLM embedding server. Repair it with /setup mlx-runtime.",
        );
    }
    probe_required(
        Evidence::Runtime,
        "Verify that the MLX embedding adapter returns usable vectors of a stable dimension.",
    )
}

fn image_checkpoint(path: &Path) -> Readiness {
    if snapshot(path).is_none() {
        return missing(
            "image_components_missing",
            "The local image checkpoint is missing a required component or weight shard.",
        );
    }
    if image::runs_on_mlx_serve(path) {
        if !image::mlx_serve_supported() {
            return missing(
                "image_platform_unsupported",
                "MLX-Serve image packs require macOS on Apple Silicon.",
            );
        }
        if !local_format::mlx_serve().is_some_and(|p| crate::platform::fs::is_executable(&p)) {
            return missing(
                "image_runtime_missing",
                "Install MLX-Serve with /setup mlx-serve to run this image checkpoint.",
            );
        }
    } else {
        if let Err(error) = image::components(path) {
            // Component planning errors use the on-disk path in diagnostics. Keep the actionable
            // layout error without publishing the absolute checkpoint location.
            let detail =
                format!("{error:#}").replace(path.to_string_lossy().as_ref(), "the checkpoint");
            return missing("image_components_unsupported", detail);
        }
        if !local_format::sd_server().is_some_and(|p| crate::platform::fs::is_executable(&p)) {
            return missing(
                "image_runtime_missing",
                "Install stable-diffusion.cpp with /setup sd-cpp to run this image checkpoint.",
            );
        }
    }
    probe_required(
        Evidence::Runtime,
        "Verify that the configured local image route can generate an image. Editing is a separate capability.",
    )
}

fn chat(
    config: &Config,
    entry: &ModelEntry,
    path: &Path,
    format: Option<LocalFormat>,
) -> Readiness {
    let Some(format) = format else {
        return unknown_kind();
    };
    if format == LocalFormat::Splash {
        return missing(
            "chat_loader_unavailable",
            "Splash bundles require LM Studio. Load it there and select the served model.",
        );
    }
    let pin = config
        .local_model_engines
        .get(&LocalEngine::model_key(&entry.selection.model))
        .copied()
        .unwrap_or_default();
    if !local_weights_present(path) {
        return missing(
            "checkpoint_incomplete",
            "The local chat checkpoint is missing weights or configuration.",
        );
    }
    if format == LocalFormat::Gguf {
        let info = local_format::gguf_info(path);
        let engines = info
            .as_ref()
            .map(local_format::GgufInfo::engines)
            .unwrap_or_default();
        if engines == Default::default() && pin == LocalEngine::Auto {
            return unknown_kind();
        }
        let loader = match GgufLoader::for_engines(engines, pin) {
            Ok(loader) => loader,
            Err(error) => return missing("chat_loader_unavailable", error.to_string()),
        };
        match loader.program() {
            Ok(path) if crate::platform::fs::is_executable(&path) => {}
            Ok(_) => {
                return missing(
                    "chat_runtime_missing",
                    "The configured GGUF runner is not executable. Repair the runtime override or install the selected engine.",
                );
            }
            Err(error) => return missing("chat_runtime_missing", error.to_string()),
        }
        if matches!(loader, GgufLoader::LlamaCpp | GgufLoader::Atomic)
            && info
                .as_ref()
                .and_then(|info| info.chat_template.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
        {
            return declared_ready();
        }
    } else {
        if !LocalEngine::choices(format, Default::default()).contains(&pin) {
            return missing(
                "chat_loader_unavailable",
                "The selected engine cannot serve this checkpoint format on this platform.",
            );
        }
        let Some(engine) = (if pin == LocalEngine::Auto {
            LocalEngine::default_for(format, Default::default())
        } else {
            Some(pin)
        }) else {
            return missing(
                "chat_loader_unavailable",
                "No supported local chat engine is available for this checkpoint format on this platform.",
            );
        };
        let installed = if engine == LocalEngine::Mlx {
            python_present(config)
        } else {
            engine.is_installed(&config.user_dir)
        };
        if !installed {
            return missing(
                "chat_runtime_missing",
                format!(
                    "Install {} with /setup {} to run this checkpoint.",
                    engine.label(),
                    engine.recipe_id().unwrap_or(engine.id())
                ),
            );
        }
        if engine == LocalEngine::Mlx {
            return mlx_chat(managed_python_venv(config).as_deref(), path);
        }
    }
    probe_required(
        Evidence::Runtime,
        "Verify that the installed runtime can load this checkpoint, apply its chat template, and return text.",
    )
}

fn mlx_chat(venv: Option<&Path>, path: &Path) -> Readiness {
    let Some(config) = read_json(&path.join("config.json")) else {
        return probe_required(
            Evidence::Metadata,
            "Cannot read the MLX checkpoint configuration. Check config.json before verifying chat.",
        );
    };
    let vlm = config_uses_mlx_vlm(&config);
    let runtime = if vlm { "mlx_vlm" } else { "mlx_lm" };
    let Some(venv) = venv else {
        return probe_required(
            Evidence::Runtime,
            format!(
                "Verify that the configured Python environment has {runtime} and can load this checkpoint."
            ),
        );
    };
    let Some(package) = python_package(venv, runtime) else {
        return missing(
            "chat_runtime_missing",
            format!(
                "{runtime} is not installed in Dial's Python environment. Repair it with /setup mlx-runtime."
            ),
        );
    };
    // A custom loader can supersede even a recognized model_type. Never inspect
    // checkpoint-supplied code or infer chat support from the text tower alone.
    if !config["model_file"].is_null() || !config["auto_map"].is_null() {
        return probe_required(
            Evidence::Metadata,
            "This checkpoint declares custom code. Review its source before loading or select a standard MLX checkpoint.",
        );
    }
    let Some(kind) = config["model_type"].as_str().filter(|kind| {
        (1..=128).contains(&kind.len())
            && kind.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }) else {
        return probe_required(
            Evidence::Metadata,
            "Check the top-level model_type in config.json and verify chat with the selected MLX runtime.",
        );
    };
    let models = package.join("models");
    let installed = |name: &str| {
        models.join(format!("{name}.py")).is_file()
            || models.join(name).join("__init__.py").is_file()
    };
    // Dial's install_mlx_compat handles this alias for both servers. Other
    // aliases may be resolved dynamically; missing files are not a refusal.
    if !(installed(kind) || (kind == "qwen4_moe" && installed("qwen4_exp"))) {
        return Readiness::new(ReadinessState::Unverified, Evidence::Runtime).reason(
            "mlx_architecture_unverified",
            format!("No matching module for {kind} was found in {runtime}. Verify chat to check for a runtime alias. If unsupported, update via /setup mlx-runtime or serve through LM Studio."),
        );
    }
    if chat_template(path).is_none_or(|s| s.trim().is_empty()) {
        return probe_required(
            Evidence::Metadata,
            "No chat template was found. Verify that the runtime provides one or select an instruct checkpoint.",
        );
    }
    if vlm {
        return probe_required(
            Evidence::Runtime,
            "Verify that MLX-VLM can load the vision and text components and return text.",
        );
    }
    declared_ready()
}

#[cfg(test)]
mod tests;
