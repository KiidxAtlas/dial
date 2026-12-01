//! Read-only discovery of embedding models already in the local Ollama store.
use super::{
    ApiProtocol, MAX_MODELS, ModelEntry, ModelKind, ModelMetadata, ModelSelection, ProviderSpec,
};
use serde::Deserialize;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

const DEFAULT_REGISTRY: &str = "registry.ollama.ai";
const MAX_STORE_ENTRIES: usize = MAX_MODELS * 4;
const MAX_MANIFEST: u64 = 64 * 1024;

pub(super) fn root() -> Option<PathBuf> {
    std::env::var_os("OLLAMA_MODELS")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::config::paths::home_dir().map(|home| home.join(".ollama/models")))
        .filter(|root| root.is_absolute())
}

fn serves_store(spec: &ProviderSpec) -> bool {
    let base = spec.base_url.trim_end_matches('/');
    spec.enabled
        && spec.protocol.unwrap_or(ApiProtocol::Ollama) == ApiProtocol::Ollama
        && spec.headers.as_deref().unwrap_or_default().is_empty()
        && spec.api_key_env.is_none()
        && spec.api_key_envs.is_empty()
        && super::super::ollama::serve::local_address(base).is_some()
        && url::Url::parse(base).is_ok_and(|url| {
            matches!(url.path().trim_end_matches('/'), "" | "/api" | "/v1")
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    config: Blob,
    layers: Vec<Blob>,
}

#[derive(Deserialize)]
struct Blob {
    #[serde(rename = "mediaType")]
    media_type: String,
    digest: String,
    size: u64,
}

impl Blob {
    fn path(&self, blobs: &Path) -> Option<PathBuf> {
        let sha = self.digest.strip_prefix("sha256:")?;
        if sha.len() != 64 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let path = blobs.join(format!("sha256-{sha}"));
        let meta = fs::symlink_metadata(&path).ok()?;
        (meta.is_file() && self.size == meta.len()).then_some(path)
    }
}

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    model_format: String,
}

fn embedding(manifest: &Path, blobs: &Path) -> Option<()> {
    let manifest: Manifest = read_json(manifest)?;
    if manifest.schema_version != 2 || manifest.layers.is_empty() {
        return None;
    }
    let cfg: Config = read_json(&manifest.config.path(blobs)?)?;
    let declares = |name: &str| cfg.capabilities.iter().any(|c| c == name);
    if declares("completion") || declares("decision") {
        return None;
    }
    let mut weights = None;
    let mut tensors = false;
    for layer in manifest.layers {
        let path = layer.path(blobs)?;
        if layer.size > 0 {
            match layer.media_type.as_str() {
                "application/vnd.ollama.image.model" => {
                    weights.get_or_insert(path);
                }
                "application/vnd.ollama.image.tensor" => tensors = true,
                _ => {}
            }
        }
    }
    if cfg.model_format == "safetensors" {
        return (declares("embedding") && (weights.is_some() || tensors)).then_some(());
    }
    if !cfg.model_format.is_empty() && cfg.model_format != "gguf" {
        return None;
    }
    let file = File::open(weights?).ok()?;
    super::super::local_format::ollama_gguf_embedding(file, declares("embedding")).then_some(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = crate::llm::read_within(File::open(path).ok()?, MAX_MANIFEST)?;
    serde_json::from_slice(&bytes).ok()
}

fn model_name(parts: &[String]) -> String {
    let [host, namespace, model, tag] = parts else {
        unreachable!("four manifest components")
    };
    if host != DEFAULT_REGISTRY {
        format!("{host}/{namespace}/{model}:{tag}")
    } else if namespace != "library" {
        format!("{namespace}/{model}:{tag}")
    } else {
        format!("{model}:{tag}")
    }
}

fn component(name: std::ffi::OsString) -> Option<String> {
    let name = name.into_string().ok()?;
    (!name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)))
    .then_some(name)
}

/// On-disk source for the picker; this never talks to a server or writes to the store.
/// When a live listing exists, the caller can restrict reads to its unclassified model IDs.
pub(super) fn installed(
    root: &Path,
    spec: &ProviderSpec,
    wanted: impl Fn(&str) -> bool,
) -> Vec<ModelEntry> {
    if !serves_store(spec) {
        return Vec::new();
    }
    let blobs = root.join("blobs");
    let manifests = root.join("manifests");
    if [&blobs, &manifests]
        .iter()
        .any(|p| !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()))
    {
        return Vec::new();
    }
    let mut pending = vec![(manifests, Vec::new())];
    let mut budget = MAX_STORE_ENTRIES;
    let mut entries = Vec::new();
    while let Some((dir, parts)) = pending.pop() {
        let Ok(dir) = fs::read_dir(dir) else { continue };
        for entry in dir.take(budget) {
            budget -= 1;
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Some(name) = component(entry.file_name()) else {
                continue;
            };
            let mut parts = parts.clone();
            parts.push(name);
            if parts.len() < 4 && kind.is_dir() {
                pending.push((entry.path(), parts));
            } else if parts.len() == 4 && kind.is_file() {
                let model = model_name(&parts);
                if !wanted(&model) || embedding(&entry.path(), &blobs).is_none() {
                    continue;
                }
                entries.push(ModelEntry {
                    selection: ModelSelection {
                        base_url: Some(spec.base_url.clone()),
                        protocol: Some(ApiProtocol::Ollama),
                        allow_insecure: spec.allow_insecure,
                        ..ModelSelection::new("ollama", &model)
                    },
                    label: model,
                    source: "Ollama (installed locally)".into(),
                    available: true,
                    metadata: ModelMetadata {
                        kind: ModelKind::Embedding,
                        ..Default::default()
                    },
                });
                if entries.len() == MAX_MODELS {
                    return entries;
                }
            }
        }
        if budget == 0 {
            break;
        }
    }
    entries
}

#[cfg(test)]
mod tests;
