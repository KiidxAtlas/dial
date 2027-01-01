//! On-disk formats of local models, detected from file layout alone (no weights are loaded).
//!
//! - **MLX**: a directory with `config.json` and complete safetensors; served by Dial's supervised
//!   MLX server, and trained directly on Apple Silicon (or PyTorch/PEFT on CUDA).
//! - **GGUF**: a `.gguf` file, or a directory holding one; served by a supervised `llama-server`
//!   (llama.cpp) for inference. Training prepares a safetensors base and exports GGUF LoRA or
//!   fused GGUF weights.
//! - **EXL3**: an ExLlamaV3 quantized checkpoint (`config.json` with `quant_method: "exl3"` plus
//!   safetensors); served by ExLlamaV3/TabbyAPI on NVIDIA CUDA hosts, with PEFT LoRA & EXL3 export.
//! - **Splash**: LM Studio's bundle (`manifest.json` plus `target/` and `tokenizer/`); only LM Studio
//!   can run it, so Dial recognises it to give an actionable error instead of a failed load.
use crate::platform::fs as platform_fs;
use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, Read, Seek};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalFormat {
    Mlx,
    Gguf,
    Exl3,
    Muse,
    Splash,
}

impl LocalFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mlx => "MLX",
            Self::Gguf => "GGUF",
            Self::Exl3 => "EXL3",
            Self::Muse => "Muse Glimmer 1.5",
            Self::Splash => "Splash",
        }
    }

    /// The format and the runtime that serves it, as `/models` describes a local model.
    pub fn serving(self) -> &'static str {
        match self {
            Self::Mlx => "MLX, served by Dial's MLX server",
            Self::Gguf => "GGUF, served by llama.cpp",
            Self::Exl3 => "EXL3, served by ExLlamaV3 (CUDA)",
            Self::Muse => "ExecuTorch, served by Muse Inference",
            Self::Splash => "Splash, LM Studio only",
        }
    }
}

/// Whether `path` is a regular file starting with the GGUF magic.
fn is_gguf_file(path: &Path) -> bool {
    if !fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let mut magic = [0u8; 4];
    fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && &magic == b"GGUF"
}

/// Standard llama.cpp split filename, shared by cache validation and download planning.
pub(crate) struct GgufShard {
    pub set: (String, u32),
    pub index: u32,
}

impl GgufShard {
    pub(crate) fn parse(path: &str) -> Option<Self> {
        Self::parse_stem(path.strip_suffix(".gguf")?)
    }

    /// GGUF and safetensors use the same numbered `-00001-of-00002` suffix.
    pub(crate) fn parse_stem(stem: &str) -> Option<Self> {
        let (head, total) = stem.rsplit_once("-of-")?;
        let (prefix, index) = head.rsplit_once('-')?;
        let digits = |text: &str| text.len() == 5 && text.bytes().all(|b| b.is_ascii_digit());
        if !digits(total) || !digits(index) {
            return None;
        }
        let (total, index): (u32, u32) = (total.parse().ok()?, index.parse().ok()?);
        (total > 0 && (1..=total).contains(&index)).then(|| Self {
            set: (prefix.to_owned(), total),
            index,
        })
    }

    fn filename(&self, index: u32) -> String {
        let (prefix, total) = &self.set;
        format!("{prefix}-{index:05}-of-{total:05}.gguf")
    }
}

fn complete_gguf_file(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if !name.ends_with(".gguf")
        || name.to_ascii_lowercase().contains("mmproj")
        || !is_gguf_file(path)
    {
        return None;
    }
    let Some(shard) = GgufShard::parse(name) else {
        return Some(path.to_path_buf());
    };
    let parent = path.parent()?;
    for index in 1..=shard.set.1 {
        if !is_gguf_file(&parent.join(shard.filename(index))) {
            return None;
        }
    }
    Some(parent.join(shard.filename(1)))
}

pub(crate) const INKLING_DRAFT: &str = "dspark-Inkling-2-Mini-Q8_0.gguf";

/// The qualified DSpark preset supports at most 4K. Select it *after* fitting the target's
/// window, never by shrinking that window or assuming an unknown server default fits.
pub fn inkling_dspark(target: &Path, serving_context: Option<u64>) -> Option<PathBuf> {
    if !matches!(serving_context, Some(1..=4096)) {
        return None;
    }
    if !matches!(
        target.file_name()?.to_str()?,
        "Inkling-2-Mini-AD-IQ2_M.gguf"
            | "Inkling-2-Mini-AD-IQ3_S.gguf"
            | "Inkling-2-Mini-AD-Q4_K.gguf"
    ) {
        return None;
    }
    let draft = target.with_file_name(INKLING_DRAFT);
    is_gguf_file(&draft).then_some(draft)
}

/// The GGUF file `llama-server` should load for `path`: the file itself, or the weights inside a
/// directory. Multimodal projectors (`mmproj*`) are never the model; for split models the first shard
/// is chosen only when every sibling shard is present. Ambiguous directories require an explicit file.
pub fn gguf_file(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return complete_gguf_file(path);
    }
    let mut models = fs::read_dir(path)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| gguf_target(&entry.path()));
    let first = models.next()?;
    models.next().is_none().then_some(first)
}

fn gguf_target(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if name == INKLING_DRAFT || GgufShard::parse(name).is_some_and(|s| s.index != 1) {
        return None;
    }
    complete_gguf_file(path)
}

/// Discover independently selectable targets in a snapshot. Follow file links to Hub blobs
/// for validation, never descend through directory links, and bound work per snapshot.
pub(in crate::llm) fn snapshot_ggufs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_owned()];
    let mut models = Vec::new();
    let mut remaining = 8192;
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok).take(remaining) {
            remaining -= 1;
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(entry.path());
            } else if let Some(model) = gguf_target(&entry.path()) {
                models.push(model);
            }
        }
        if remaining == 0 {
            break;
        }
    }
    models.sort();
    models
}

/// The multimodal projector (`mmproj*.gguf`) next to the GGUF model at `path`, if any.
pub fn gguf_projector(path: &Path) -> Option<PathBuf> {
    let dir = if path.is_dir() { path } else { path.parent()? };
    let mut projectors: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|file| {
            file.extension().is_some_and(|ext| ext == "gguf")
                && file
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().to_lowercase().contains("mmproj"))
                && is_gguf_file(file)
        })
        .collect();
    projectors.sort();
    projectors.into_iter().next()
}

fn is_splash(path: &Path) -> bool {
    path.join("manifest.json").is_file()
        && path.join("target").is_dir()
        && path.join("tokenizer").is_dir()
}

/// Whether `path/config.json` declares an ExLlamaV3 (EXL3) quantized checkpoint.
fn is_exl3_config(path: &Path) -> bool {
    let Ok(file) = fs::File::open(path.join("config.json")) else {
        return false;
    };
    let Some(bytes) = crate::llm::read_within(file, 1024 * 1024) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let quant = value.get("quantization_config");
    let method_is_exl3 = quant
        .and_then(|q| q.get("quant_method"))
        .and_then(|v| v.as_str())
        .is_some_and(|m| m.eq_ignore_ascii_case("exl3") || m.eq_ignore_ascii_case("exllamav3"));
    let has_exl3_section =
        value.get("exl3_config").is_some() || quant.and_then(|q| q.get("exl3_config")).is_some();
    method_is_exl3 || has_exl3_section
}

/// Cache layout from muse-inference 0.1.0rc5 models.yaml. A .pte alone is not a
/// model identity; CUDA also requires the matching compiled delegate beside it.
pub const MUSE_REPO: &str = "meta-models/Muse-Glimmer-1.5-30B-ExecuTorch";
pub const MUSE_DOWNLOAD_REVISION: &str = "e290bb1556dce9ffc4d90b19ee819ea3b5ad89f9";
// The original rc5 revision disappeared upstream, but existing local exports still work.
const MUSE_LEGACY_REVISION: &str = "714575d0b22c7d1b8a2afe35830c648fa6157bb5";

/// Complete, host-compatible Glimmer exports in known Hub snapshots.
pub fn muse_models(cache: &Path) -> impl Iterator<Item = PathBuf> {
    let root = cache
        .join(format!("models--{}", MUSE_REPO.replace('/', "--")))
        .join("snapshots");
    let variants: &[(&str, u64, Option<u64>)] =
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            &[("metal-int4-text", 16_239_454_976, None)]
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            &[
                ("cuda-int4-text", 341_855_424, Some(16_130_275_456)),
                ("cuda-nvfp4-text", 101_060_720, Some(17_543_695_488)),
            ]
        } else {
            &[]
        };
    variants
        .iter()
        .flat_map(|variant| {
            [MUSE_DOWNLOAD_REVISION, MUSE_LEGACY_REVISION].map(|rev| (variant, rev))
        })
        .filter_map(move |(&(variant, size, delegate), revision)| {
            let dir = root.join(revision).join(variant);
            let model = dir.join("model.pte");
            let complete = |file: &Path, bytes| {
                file.metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == bytes)
            };
            (complete(&model, size)
                && delegate.is_none_or(|n| complete(&dir.join("aoti_cuda_blob.ptd"), n)))
            .then_some(model)
        })
}

pub(crate) fn is_muse_model(path: &Path) -> bool {
    path.ends_with("model.pte")
        && path
            .ancestors()
            .nth(5)
            .is_some_and(|cache| muse_models(cache).any(|p| p == path))
}

/// Detect the format of a local model path. EXL3 directories also contain `config.json` and
/// `.safetensors`, so EXL3 metadata is checked before claiming MLX.
pub fn detect(path: &Path) -> Option<LocalFormat> {
    if is_muse_model(path) {
        return Some(LocalFormat::Muse);
    }
    if path.is_dir() {
        if is_splash(path) {
            return Some(LocalFormat::Splash);
        }
        let has_safetensors = path.join("config.json").is_file()
            && fs::read_dir(path)
                .ok()?
                .filter_map(Result::ok)
                .any(|entry| {
                    entry
                        .path()
                        .extension()
                        .is_some_and(|ext| ext == "safetensors")
                });
        if has_safetensors {
            if is_exl3_config(path) {
                return Some(LocalFormat::Exl3);
            }
            return Some(LocalFormat::Mlx);
        }
    }
    gguf_file(path).map(|_| LocalFormat::Gguf)
}

/// The `llama-server` executable: `DIAL_LLAMA_SERVER`, else `PATH` or a common package-manager
/// location, else Dial's own install (`/setup llama-cpp`, at `tools/llama-cpp` as
/// `setup::deps::install_dir` lays it out).
pub fn llama_server() -> Option<PathBuf> {
    find_server("llama-cpp", "llama-server")
}

/// Never fall back to stock `llama-server` for an explicit Atomic selection.
pub fn atomic_server() -> Option<PathBuf> {
    find_server("atomic-engine", "atomic-llama-server")
}

/// stable-diffusion.cpp's `sd-server`, which serves downloaded image checkpoints:
/// `DIAL_SD_SERVER`, else `PATH` or a common package-manager location, else Dial's own install
/// (`/setup sd-cpp`, at `tools/sd-cpp`).
pub fn sd_server() -> Option<PathBuf> {
    find_server("sd-cpp", "sd-server")
}

/// MLX-Serve's `mlx-serve`, which serves downloaded MLX chat models and image packs on Apple
/// Silicon: `DIAL_MLX_SERVE`, else `PATH` or a common package-manager location, else Dial's own
/// install (`/setup mlx-serve`, at `tools/mlx-serve`).
pub fn mlx_serve() -> Option<PathBuf> {
    find_server("mlx-serve", "mlx-serve")
}

/// vLLM-MLX (`vllm-mlx`), a continuous-batching OpenAI-compatible MLX server for Apple Silicon:
/// `DIAL_VLLM_MLX_SERVER`, else `PATH`, else Dial's install under `tools/vllm-mlx`.
pub fn vllm_mlx_server() -> Option<PathBuf> {
    find_server("vllm-mlx", "vllm-mlx")
}

/// The same Muse CLI handles the confirmed pull and supervised serving.
pub fn muse_server() -> Option<PathBuf> {
    find_server("muse-inference", "muse-inference")
}

/// ik_llama.cpp's `ik-llama-server` executable (IQK quantization & MoE GGUF fork):
/// `DIAL_IK_LLAMA_SERVER`, else `PATH`, else Dial's install under `tools/ik-llama`.
pub fn ik_llama_server() -> Option<PathBuf> {
    find_server("ik-llama", "ik-llama-server")
}

/// mistral.rs's `mistralrs-server` executable (Rust Metal/CUDA/CPU server for GGUF & Safetensors):
/// `DIAL_MISTRALRS_SERVER`, else `PATH`, else Dial's install under `tools/mistral-rs`.
pub fn mistralrs_server() -> Option<PathBuf> {
    find_server("mistral-rs", "mistralrs-server")
}

/// vLLM's `vllm` CLI server (Linux CUDA/ROCm/CPU server for HuggingFace Safetensors + LoRA):
/// `DIAL_VLLM_SERVER`, else `PATH`, else Dial's install under `tools/vllm`.
pub fn vllm_server() -> Option<PathBuf> {
    find_server("vllm", "vllm")
}

/// SGLang's `sglang` server CLI (Linux CUDA RadixAttention server for Safetensors + LoRA):
/// `DIAL_SGLANG_SERVER`, else `PATH`, else Dial's install under `tools/sglang`.
pub fn sglang_server() -> Option<PathBuf> {
    find_server("sglang", "sglang")
}

/// ExLlamaV3 / TabbyAPI local server executable (NVIDIA CUDA hosts):
/// `DIAL_EXL3_SERVER`, else `PATH`, else Dial's install under `tools/exl3`.
pub fn exl3_server() -> Option<PathBuf> {
    find_server("exl3", "exllamav3-server")
}

/// Whether Dial's private Python MLX environment exists under `user_dir`.
pub fn mlx_python_ready(user_dir: &Path) -> bool {
    let venv = crate::config::paths::python_dir(user_dir).join(".venv");
    let bin = if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    };
    platform_fs::is_executable(&bin)
}
/// llama.cpp's `llama-quantize` executable for quantizing exported F16 GGUF checkpoints:
/// `DIAL_LLAMA_QUANTIZE`, else `PATH`, else Dial's install under `tools/llama-cpp`.
pub fn llama_quantize() -> Option<PathBuf> {
    let dirs = platform_fs::system_program_dirs();
    resolve_server(
        "DIAL_LLAMA_QUANTIZE",
        "llama-cpp",
        "llama-quantize",
        &crate::config::types::default_user_dir(),
        &dirs,
    )
}

/// llama.cpp's `convert_hf_to_gguf.py` script if installed alongside llama.cpp or via env.
pub fn convert_hf_to_gguf() -> Option<PathBuf> {
    find_helper_script("DIAL_CONVERT_HF_TO_GGUF", "convert_hf_to_gguf.py")
}

/// llama.cpp's `convert_lora_to_gguf.py` script if installed alongside llama.cpp or via env.
pub fn convert_lora_to_gguf() -> Option<PathBuf> {
    find_helper_script("DIAL_CONVERT_LORA_TO_GGUF", "convert_lora_to_gguf.py")
}

fn find_helper_script(variable: &str, name: &str) -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os(variable).filter(|v| !v.is_empty()) {
        let path = PathBuf::from(explicit);
        return path.is_file().then_some(path);
    }
    if let Some(server) = llama_server()
        && let Some(dir) = server.parent()
    {
        for candidate in [dir.join(name), dir.join("../share/llama.cpp").join(name)] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(found) = find_server_on_path(name) {
        return Some(found);
    }
    let user_dir = crate::config::types::default_user_dir();
    if !user_dir.as_os_str().is_empty() {
        let managed = crate::config::paths::tools_dir(&user_dir)
            .join("llama-cpp")
            .join(name);
        if managed.is_file() {
            return Some(managed);
        }
    }
    None
}

/// Explicit server executable override for a local inference setup recipe.
pub fn server_variable(id: &str) -> Option<&'static str> {
    Some(match id {
        "llama-cpp" => "DIAL_LLAMA_SERVER",
        "atomic-engine" => "DIAL_ATOMIC_SERVER",
        "sd-cpp" => "DIAL_SD_SERVER",
        "mlx-serve" => "DIAL_MLX_SERVE",
        "vllm-mlx" => "DIAL_VLLM_MLX_SERVER",
        "muse-inference" => "DIAL_MUSE_INFERENCE",
        "ik-llama" => "DIAL_IK_LLAMA_SERVER",
        "mistral-rs" => "DIAL_MISTRALRS_SERVER",
        "vllm" => "DIAL_VLLM_SERVER",
        "sglang" => "DIAL_SGLANG_SERVER",
        "exl3" | "tabbyapi" => "DIAL_EXL3_SERVER",
        _ => return None,
    })
}

/// The executable the user configured for a recipe: its environment variable, else their saved
/// choice. Returns even broken ones for setup diagnostics; never mask them with another install.
pub fn server_override(id: &str, user_dir: &Path) -> Option<PathBuf> {
    program_override(server_variable(id)?, &platform_fs::system_program_dirs())
        .or_else(|| chosen_server(id, user_dir))
}

/// Saved executable choices by recipe id. They apply to every project, and are read on each lookup
/// so a new choice needs no restart.
fn server_choices_path(user_dir: &Path) -> PathBuf {
    crate::config::paths::tools_dir(user_dir).join("executables.json")
}

fn server_choices(user_dir: &Path) -> anyhow::Result<std::collections::BTreeMap<String, PathBuf>> {
    let path = server_choices_path(user_dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => {
            return Err(anyhow::Error::new(error).context(format!("reading {}", path.display())));
        }
    };
    serde_json::from_slice(&bytes).with_context(|| format!("reading {}", path.display()))
}

/// The executable the user chose for `id`, whether or not it still runs.
pub fn chosen_server(id: &str, user_dir: &Path) -> Option<PathBuf> {
    if user_dir.as_os_str().is_empty() {
        return None;
    }
    server_choices(user_dir)
        .ok()?
        .remove(id)
        .filter(|path| path.is_absolute())
}

/// Save (`Some`) or forget (`None`) the executable for `id`. Callers check that it runs first.
pub fn save_chosen_server(id: &str, program: Option<&Path>, user_dir: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        server_variable(id).is_some(),
        "{id} does not take an existing executable"
    );
    anyhow::ensure!(!user_dir.as_os_str().is_empty(), "no Dial user folder");
    anyhow::ensure!(
        program.is_none_or(Path::is_absolute),
        "choose the executable by its full path"
    );
    let path = server_choices_path(user_dir);
    std::fs::create_dir_all(crate::config::paths::tools_dir(user_dir))?;
    let _lock = crate::config::settings_store::locked(&path)?;
    let mut choices = server_choices(user_dir)?;
    match program {
        Some(program) => choices.insert(id.to_owned(), program.to_path_buf()),
        None => choices.remove(id),
    };
    crate::platform::atomic::write_private(&path, &serde_json::to_vec_pretty(&choices)?)
}

fn program_override(variable: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(variable).filter(|v| !v.is_empty())?);
    let resolved = if path.components().count() == 1 {
        path.to_str()
            .and_then(|name| platform_fs::system_candidates(name, dirs).next())
    } else {
        platform_fs::executable_candidate(&path)
    };
    Some(resolved.unwrap_or(path))
}

fn find_server(install: &str, program: &str) -> Option<PathBuf> {
    server_in(
        install,
        program,
        &crate::config::types::default_user_dir(),
        &platform_fs::system_program_dirs(),
    )
}

/// Resolve a server recipe against the same environment for setup and inference.
pub fn server_in(id: &str, program: &str, user_dir: &Path, dirs: &[PathBuf]) -> Option<PathBuf> {
    let variable = server_variable(id)?;
    if Path::new(program).file_name() != Some(program.as_ref()) {
        return None;
    }
    let program = program
        .strip_suffix(std::env::consts::EXE_SUFFIX)
        .unwrap_or(program);
    if program_override(variable, dirs).is_none()
        && let Some(chosen) = chosen_server(id, user_dir)
    {
        return platform_fs::is_executable(&chosen).then_some(chosen);
    }
    let resolved = resolve_server(variable, id, program, user_dir, dirs);
    if id == "exl3" && resolved.is_none() {
        return resolve_server(variable, "tabbyapi", "tabbyapi", user_dir, dirs);
    }
    resolved
}

/// A server program: the explicit `variable`, then `PATH`, then Dial's install under
/// `tools/<install>` (or its `bin`/`Scripts` venv directory).
fn resolve_server(
    variable: &str,
    install: &str,
    program: &str,
    user_dir: &Path,
    dirs: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(explicit) = program_override(variable, dirs) {
        return (explicit.components().count() > 1 && platform_fs::is_executable(&explicit))
            .then_some(explicit);
    }
    if let Some(found) = platform_fs::system_candidates(program, dirs).next() {
        return Some(found);
    }
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    if !user_dir.as_os_str().is_empty() {
        let root = crate::config::paths::tools_dir(user_dir).join(install);
        for candidate in [
            root.join(&name),
            root.join("bin").join(&name),
            root.join("Scripts").join(&name),
        ] {
            if platform_fs::is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}
/// Search PATH first; graphical launches may omit the package-manager directories.
pub(in crate::llm) fn find_server_on_path(name: &str) -> Option<PathBuf> {
    platform_fs::system_program(name)
}

/// Whether the local model `model` (a path) is served by a Dial-launched `llama-server`.
pub fn serves_with_llama_cpp(model: &str) -> bool {
    !model.is_empty() && detect(Path::new(model)) == Some(LocalFormat::Gguf)
}

/// Hyperparameters read from a GGUF header. Only metadata is parsed; tensor data is never read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GgufInfo {
    pub architecture: Option<String>,
    /// `tokenizer.chat_template`, the Jinja template `llama-server --jinja` renders.
    pub chat_template: Option<String>,
    /// Native training context (`<arch>.context_length`).
    pub context_length: Option<u64>,
    pub block_count: Option<u64>,
    pub head_count: Option<u64>,
    /// KV heads; per-layer arrays report their maximum.
    pub head_count_kv: Option<u64>,
    pub embedding_length: Option<u64>,
    /// `0` is none; the numbered llama.cpp pooling modes are embedding/ranking metadata.
    pub pooling_type: Option<u64>,
    pub key_length: Option<u64>,
    pub value_length: Option<u64>,
    /// MLA latent rank (DeepSeek-style attention), which replaces per-head K/V in the cache.
    pub kv_lora_rank: Option<u64>,
    pub rope_dimension_count: Option<u64>,
    /// Hybrid recurrent models: every Nth layer is full attention and the rest keep no KV cache.
    pub full_attention_interval: Option<u64>,
    /// `general.sampling.temp`: the sampler temperature the model was published with.
    pub sampling_temp: Option<f64>,
    /// `general.sampling.top_p`, `general.sampling.top_k` and `general.sampling.min_p`: the other
    /// sampler defaults llama.cpp converters write into the header.
    pub sampling_top_p: Option<f64>,
    pub sampling_top_k: Option<u64>,
    pub sampling_min_p: Option<f64>,
    /// `general.sampling.penalty_repeat`: the repetition penalty (llama.cpp's `repeat_penalty`;
    /// 1.0 is neutral).
    pub sampling_penalty_repeat: Option<f64>,
}

impl GgufInfo {
    pub fn engines(&self) -> super::local_runtime::GgufEngines {
        self.architecture
            .as_deref()
            .map(super::local_runtime::GgufEngines::for_architecture)
            .unwrap_or_default()
    }
}

/// Header metadata of the GGUF model at `path` (a file or a directory holding one).
pub fn gguf_info(path: &Path) -> Option<GgufInfo> {
    let file = gguf_file(path)?;
    let mut reader = BufReader::new(fs::File::open(file).ok()?);
    let (mut strings, numbers, floats) = read_gguf_metadata(&mut reader).ok()?;
    let architecture = strings.remove("general.architecture");
    let arch = architecture.clone()?;
    let number = |key: &str| numbers.get(&format!("{arch}.{key}")).copied();
    Some(GgufInfo {
        architecture,
        chat_template: strings.remove("tokenizer.chat_template"),
        context_length: number("context_length"),
        block_count: number("block_count"),
        head_count: number("attention.head_count"),
        head_count_kv: number("attention.head_count_kv"),
        embedding_length: number("embedding_length"),
        pooling_type: number("pooling_type"),
        key_length: number("attention.key_length"),
        value_length: number("attention.value_length"),
        kv_lora_rank: number("attention.kv_lora_rank"),
        rope_dimension_count: number("rope.dimension_count"),
        full_attention_interval: number("full_attention_interval"),
        sampling_temp: floats.get("general.sampling.temp").copied(),
        sampling_top_p: floats.get("general.sampling.top_p").copied(),
        sampling_top_k: numbers.get("general.sampling.top_k").copied(),
        sampling_min_p: floats.get("general.sampling.min_p").copied(),
        sampling_penalty_repeat: floats.get("general.sampling.penalty_repeat").copied(),
    })
}

/// Bytes of GGUF weights `llama-server` loads for `path`: the selected file plus its sibling shards.
pub fn gguf_weight_bytes(path: &Path) -> Option<u64> {
    let file = gguf_file(path)?;
    let Some(shard) = GgufShard::parse(file.file_name()?.to_str()?) else {
        return Some(fs::metadata(&file).ok()?.len());
    };
    let parent = file.parent()?;
    (1..=shard.set.1).try_fold(0u64, |total, index| {
        total.checked_add(fs::metadata(parent.join(shard.filename(index))).ok()?.len())
    })
}

const GGUF_MAX_KEYS: u64 = 1 << 16;
const GGUF_MAX_KEY_BYTES: u64 = 1 << 16;
/// Chat templates beyond this are skipped rather than buffered.
const GGUF_MAX_TEMPLATE_BYTES: u64 = 1 << 20;
/// String values kept from the header; every other string is skipped without buffering.
const GGUF_STRINGS: [&str; 2] = ["general.architecture", "tokenizer.chat_template"];
/// Float keys kept from the header (llama.cpp sampler defaults); other floats are skipped.
const GGUF_SAMPLING_FLOATS: [&str; 4] = [
    "general.sampling.temp",
    "general.sampling.top_p",
    "general.sampling.min_p",
    "general.sampling.penalty_repeat",
];

/// Read only a bounded header prefix of an Ollama GGUF blob (which has no `.gguf` suffix).
/// A valid GGUF header must either accompany explicit embedding-only manifest metadata or
/// declare the architecture's `pooling_type`. An embedding-like filename is not evidence.
pub(in crate::llm) fn ollama_gguf_embedding(mut file: fs::File, declared: bool) -> bool {
    if declared {
        return gguf_keys(&mut file).is_ok();
    }
    fn detect(reader: &mut std::io::Cursor<Vec<u8>>) -> std::io::Result<bool> {
        let mut arch = None;
        let mut pooling = Vec::new();
        for _ in 0..gguf_keys(reader)?.min(128) {
            let (key, kind) = gguf_key(reader)?;
            if key == "general.architecture" && kind == 8 {
                let len = read_u64(reader)?;
                if len > 128 {
                    return Ok(false);
                }
                let mut value = vec![0; len as usize];
                reader.read_exact(&mut value)?;
                arch = String::from_utf8(value).ok();
            } else if let Some(prefix) = key.strip_suffix(".pooling_type") {
                if read_value(reader, kind, true)?.is_some() {
                    pooling.push(prefix.to_owned());
                }
            } else {
                skip_gguf_value(reader, kind)?;
            }
            if arch.as_ref().is_some_and(|arch| pooling.contains(arch)) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    let mut prefix = Vec::new();
    file.take(64 * 1024).read_to_end(&mut prefix).is_ok()
        && detect(&mut std::io::Cursor::new(prefix)).unwrap_or(false)
}

/// Strings, integers and the `GGUF_SAMPLING_FLOATS` floats of a header's key/value section.
type GgufMetadata = (
    HashMap<String, String>,
    HashMap<String, u64>,
    HashMap<String, f64>,
);

fn gguf_keys(reader: &mut impl Read) -> std::io::Result<u64> {
    let invalid = |message| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic)?;
    if &magic != b"GGUF" {
        return Err(invalid("not a GGUF file"));
    }
    if !(2..=3).contains(&read_u32(reader)?) {
        return Err(invalid("unsupported GGUF version"));
    }
    let _tensors = read_u64(reader)?;
    let keys = read_u64(reader)?;
    if keys > GGUF_MAX_KEYS {
        return Err(invalid("too many GGUF metadata keys"));
    }
    Ok(keys)
}

fn gguf_key(reader: &mut impl Read) -> std::io::Result<(String, u32)> {
    let length = read_u64(reader)?;
    if length > GGUF_MAX_KEY_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "GGUF key too long",
        ));
    }
    let mut key = vec![0u8; length as usize];
    reader.read_exact(&mut key)?;
    Ok((
        String::from_utf8_lossy(&key).into_owned(),
        read_u32(reader)?,
    ))
}

/// Reads the key/value section: the strings in `GGUF_STRINGS` and every integer (or the maximum of
/// every integer array) outside the tokenizer, skipping everything else without buffering it.
fn read_gguf_metadata<R: Read + Seek>(reader: &mut R) -> std::io::Result<GgufMetadata> {
    let keys = gguf_keys(reader)?;
    let (mut strings, mut numbers, mut floats) = (HashMap::new(), HashMap::new(), HashMap::new());
    for _ in 0..keys {
        let (key, kind) = gguf_key(reader)?;
        let wanted = !key.starts_with("tokenizer.");
        match kind {
            8 if GGUF_STRINGS.contains(&key.as_str()) => {
                let length = read_u64(reader)?;
                if length > GGUF_MAX_TEMPLATE_BYTES {
                    seek_forward(reader, length)?;
                    continue;
                }
                let mut text = vec![0u8; length as usize];
                reader.read_exact(&mut text)?;
                strings.insert(key, String::from_utf8_lossy(&text).into_owned());
            }
            9 => {
                let item = read_u32(reader)?;
                let count = read_u64(reader)?;
                match integer_width(item) {
                    // Unwanted or non-integer fixed-width arrays are skipped in one seek.
                    Some(width) if !wanted || matches!(item, 6 | 7 | 12) => {
                        seek_forward(reader, count.saturating_mul(width))?;
                    }
                    Some(_) => {
                        if count > GGUF_MAX_KEYS {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "GGUF numeric array too long",
                            ));
                        }
                        let mut largest = None;
                        for _ in 0..count {
                            largest = largest.max(read_value(reader, item, true)?);
                        }
                        if let Some(value) = largest {
                            numbers.insert(key, value);
                        }
                    }
                    // Strings vary in size and are skipped one by one; nested arrays are rejected.
                    None => {
                        if count > (1 << 22) {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "GGUF metadata array too long",
                            ));
                        }
                        for _ in 0..count {
                            read_value(reader, item, false)?;
                        }
                    }
                }
            }
            6 | 12 if GGUF_SAMPLING_FLOATS.contains(&key.as_str()) => {
                let value = if kind == 6 {
                    f64::from(f32::from_bits(read_u32(reader)?))
                } else {
                    f64::from_bits(read_u64(reader)?)
                };
                floats.insert(key, value);
            }
            _ => {
                if let Some(value) = read_value(reader, kind, wanted)? {
                    numbers.insert(key, value);
                }
            }
        }
    }
    Ok((strings, numbers, floats))
}

/// SHA-256 (lowercase hex) of the `tokenizer.ggml.tokens` array in a GGUF header: the vocabulary a
/// draft model must share with its target for speculative decoding. Only the header is read.
pub(crate) fn gguf_tokenizer_digest(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    // A single token longer than this is not a real vocabulary entry; refuse the file.
    const MAX_TOKEN_BYTES: u64 = 1 << 16;
    let mut reader = BufReader::new(fs::File::open(gguf_file(path)?).ok()?);
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic).ok()?;
    let version = read_u32(&mut reader).ok()?;
    if &magic != b"GGUF" || !(2..=3).contains(&version) {
        return None;
    }
    read_u64(&mut reader).ok()?;
    let keys = read_u64(&mut reader).ok()?;
    if keys > GGUF_MAX_KEYS {
        return None;
    }
    for _ in 0..keys {
        let length = read_u64(&mut reader).ok()?;
        if length > GGUF_MAX_KEY_BYTES {
            return None;
        }
        let mut key = vec![0u8; length as usize];
        reader.read_exact(&mut key).ok()?;
        let kind = read_u32(&mut reader).ok()?;
        if key == b"tokenizer.ggml.tokens" && kind == 9 {
            if read_u32(&mut reader).ok()? != 8 {
                return None;
            }
            let count = read_u64(&mut reader).ok()?;
            let mut hasher = Sha256::new();
            hasher.update(count.to_le_bytes());
            for _ in 0..count {
                let length = read_u64(&mut reader).ok()?;
                if length > MAX_TOKEN_BYTES {
                    return None;
                }
                let mut token = vec![0u8; length as usize];
                reader.read_exact(&mut token).ok()?;
                hasher.update(length.to_le_bytes());
                hasher.update(&token);
            }
            return Some(crate::hex(&hasher.finalize()));
        }
        skip_gguf_value(&mut reader, kind).ok()?;
    }
    None
}

/// Skips one header value of `kind` without buffering it; arrays of any element type are skipped.
fn skip_gguf_value<R: Read + Seek>(reader: &mut R, kind: u32) -> std::io::Result<()> {
    if kind != 9 {
        return read_value(reader, kind, false).map(|_| ());
    }
    let item = read_u32(reader)?;
    let count = read_u64(reader)?;
    match integer_width(item) {
        Some(width) => seek_forward(reader, count.saturating_mul(width)),
        None => {
            for _ in 0..count {
                read_value(reader, item, false)?;
            }
            Ok(())
        }
    }
}

/// Byte width of a fixed-size GGUF scalar type (integers, floats and bool).
fn integer_width(kind: u32) -> Option<u64> {
    match kind {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

/// Reads one scalar or string value; returns non-negative integers when `keep` is set.
fn read_value<R: Read + Seek>(
    reader: &mut R,
    kind: u32,
    keep: bool,
) -> std::io::Result<Option<u64>> {
    let mut buffer = [0u8; 8];
    let value = match kind {
        0 => {
            reader.read_exact(&mut buffer[..1])?;
            Some(u64::from(buffer[0]))
        }
        1 => {
            reader.read_exact(&mut buffer[..1])?;
            u64::try_from(buffer[0] as i8).ok()
        }
        2 => {
            reader.read_exact(&mut buffer[..2])?;
            Some(u64::from(u16::from_le_bytes([buffer[0], buffer[1]])))
        }
        3 => {
            reader.read_exact(&mut buffer[..2])?;
            u64::try_from(i16::from_le_bytes([buffer[0], buffer[1]])).ok()
        }
        4 => Some(u64::from(read_u32(reader)?)),
        5 => u64::try_from(read_u32(reader)? as i32).ok(),
        10 => Some(read_u64(reader)?),
        11 => u64::try_from(read_u64(reader)? as i64).ok(),
        6 | 7 | 12 => {
            seek_forward(reader, integer_width(kind).unwrap_or(0))?;
            None
        }
        8 => {
            let length = read_u64(reader)?;
            seek_forward(reader, length)?;
            None
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unsupported GGUF value type",
            ));
        }
    };
    Ok(value.filter(|_| keep))
}

fn seek_forward<R: Seek>(reader: &mut R, bytes: u64) -> std::io::Result<()> {
    let bytes = i64::try_from(bytes).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "GGUF length out of range")
    })?;
    // `BufReader::seek` always drops its buffer; tokenizer tables skip one string at a time.
    reader.seek_relative(bytes)
}

fn read_u32<R: Read>(reader: &mut R) -> std::io::Result<u32> {
    let mut bytes = [0u8; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64<R: Read>(reader: &mut R) -> std::io::Result<u64> {
    let mut bytes = [0u8; 8];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub mod gguf_fixtures;

#[cfg(test)]
pub(crate) mod gguf_metadata_tests;
