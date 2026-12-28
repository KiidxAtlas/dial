//! Facts about the local server and model behind a route, read from the servers' native APIs and
//! the model's own files: the server kind, its slot count, whether the model's template exposes a
//! thinking switch, the window memory affords, smaller draft models with the same tokenizer, and
//! unloading a model Dial loaded. Only loopback/private hosts are asked.

use super::local_fit::{self, Architecture};
use super::local_format::{self, GgufInfo, LocalFormat};
use crate::llm::catalog;
use crate::llm::model_config::{RequestHeader, ResolvedHeaders, resolve_headers};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// Effort levels a local server's chat template declares (`reasoning_effort`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EffortCaps {
    pub none: bool,
    pub minimal: bool,
    pub low: bool,
    pub medium: bool,
    pub high: bool,
    pub max: bool,
}

impl EffortCaps {
    pub fn is_empty(self) -> bool {
        !(self.none || self.minimal || self.low || self.medium || self.high || self.max)
    }
    /// LM Studio's `capabilities.reasoning.allowed_options`; its `off` is `none` on the wire.
    pub fn from_lm_studio(options: &[String]) -> Option<Self> {
        let mut caps = Self::default();
        for option in options {
            caps.add_level(if option == "off" { "none" } else { option });
        }
        (!caps.is_empty()).then_some(caps)
    }

    /// Ordered list of Dial `ReasoningEffort` variants supported by this local template/server.
    pub fn to_reasoning_efforts(self) -> Vec<crate::llm::profiles::ReasoningEffort> {
        use crate::llm::profiles::ReasoningEffort;
        let mut levels = Vec::new();
        if self.none {
            levels.push(ReasoningEffort::None);
        }
        if self.minimal {
            levels.push(ReasoningEffort::Minimal);
        }
        if self.low {
            levels.push(ReasoningEffort::Low);
        }
        if self.medium {
            levels.push(ReasoningEffort::Medium);
        }
        if self.high {
            levels.push(ReasoningEffort::High);
        }
        if self.max {
            levels.push(ReasoningEffort::Max);
        }
        levels
    }

    fn add_level(&mut self, name: &str) {
        match name.trim().to_ascii_lowercase().as_str() {
            "none" => self.none = true,
            "minimal" => self.minimal = true,
            "low" => self.low = true,
            "medium" => self.medium = true,
            "high" => self.high = true,
            "max" | "xhigh" => self.max = true,
            _ => {}
        }
    }

    /// Standard effort trio when a template accepts `reasoning_effort` without enumerating levels.
    fn standard() -> Self {
        Self {
            low: true,
            medium: true,
            high: true,
            ..Self::default()
        }
    }

    /// Infers `reasoning_effort` support from a Jinja chat template when it references
    /// `reasoning_effort`.
    pub fn from_template(template: &str) -> Option<Self> {
        if !template.contains(EFFORT_MARKER) {
            return None;
        }
        let mut caps = Self::default();
        for level in ["none", "minimal", "low", "medium", "high", "max", "xhigh"] {
            let double = format!("\"{level}\"");
            let single = format!("'{level}'");
            if template.contains(&double) || template.contains(&single) {
                caps.add_level(level);
            }
        }
        Some(if caps.is_empty() {
            Self::standard()
        } else {
            caps
        })
    }

    /// Reads llama.cpp `/props` `chat_template_caps` (`supports_reasoning_effort` and
    /// `reasoning_effort_levels`), falling back to the raw `chat_template` when caps omit it.
    pub fn from_llama_props(props: &Value) -> Option<Self> {
        let caps = &props["chat_template_caps"];
        match caps
            .get("supports_reasoning_effort")
            .and_then(Value::as_bool)
        {
            Some(false) => None,
            Some(true) => {
                let mut found = Self::default();
                if let Some(levels) = caps
                    .get("reasoning_effort_levels")
                    .and_then(Value::as_array)
                {
                    for level in levels.iter().filter_map(Value::as_str) {
                        found.add_level(level);
                    }
                }
                if !found.is_empty() {
                    Some(found)
                } else {
                    props["chat_template"]
                        .as_str()
                        .and_then(Self::from_template)
                        .or_else(|| Some(Self::standard()))
                }
            }
            None => props["chat_template"]
                .as_str()
                .and_then(Self::from_template),
        }
    }

    /// Effort for planning, fresh user turns, failed rounds, and plan changes.
    pub fn pick_planning(self) -> Option<&'static str> {
        if self.medium {
            Some("medium")
        } else if self.low {
            Some("low")
        } else if self.high {
            Some("high")
        } else {
            None
        }
    }

    /// Effort for routine continuations after a successful tool round.
    pub fn pick_routine(self) -> Option<&'static str> {
        if self.low {
            Some("low")
        } else if self.minimal {
            Some("minimal")
        } else if self.none {
            Some("none")
        } else if self.medium {
            Some("medium")
        } else {
            None
        }
    }

    /// Effort for loop retries and side requests.
    pub fn pick_recovery(self) -> Option<&'static str> {
        if self.minimal {
            Some("minimal")
        } else if self.none {
            Some("none")
        } else if self.low {
            Some("low")
        } else {
            None
        }
    }
}

/// What one local server reports about itself and the model it serves.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ServerFacts {
    /// Parallel decoding slots (llama.cpp `total_slots`), when the server declares them.
    pub slots: Option<u32>,
    /// Whether the model's chat template or server exposes a thinking switch. `Some(false)` is a
    /// known absence; `None` is unknown.
    pub thinking_switch: Option<bool>,
    /// Graded `reasoning_effort` levels the server/template supports (`None` when unsupported or
    /// unknown).
    pub effort_caps: Option<EffortCaps>,
    /// Whether the server reports native tool support for the model: llama.cpp's chat-template
    /// capabilities, Ollama's `capabilities` (`tools`), LM Studio's `capabilities` (`tool_use`).
    /// `Some(false)` is a reported absence; `None` is unknown, including servers that report no
    /// capability list at all.
    pub native_tools: Option<bool>,
    /// Generation settings the server applies to a request that omits them.
    pub defaults: ServerDefaults,
    /// Whether the model renders thinking from earlier assistant turns by default, so replaying it
    /// matches how the model is meant to run. `false` also covers unknown.
    pub preserves_thinking: bool,
}

/// Generation defaults a server reports for the model: llama.cpp `/props`
/// `default_generation_settings`, Ollama `/api/show` `parameters` (the Modelfile). Each applies to a
/// request field Dial omits. `None` means the server did not report it; LM Studio and Dial's own
/// runtime report none. Values the server keeps built in but does not report are not guessed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ServerDefaults {
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u64>,
    pub min_p: Option<f64>,
    pub output: Option<OutputDefault>,
}

/// A server's default output allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputDefault {
    /// A negative count (llama.cpp `n_predict`, Ollama `num_predict`): no fixed limit.
    Unlimited,
    Tokens(u64),
}

impl OutputDefault {
    fn from_count(count: i64) -> Self {
        u64::try_from(count).map_or(Self::Unlimited, Self::Tokens)
    }
}

impl ServerDefaults {
    /// JSON for request records: numbers, `"unlimited"` for the output allowance, null when unknown.
    pub fn to_json(&self) -> Value {
        json!({
            "temperature": self.temperature,
            "top_p": self.top_p,
            "top_k": self.top_k,
            "min_p": self.min_p,
            "max_tokens": match self.output {
                Some(OutputDefault::Unlimited) => json!("unlimited"),
                Some(OutputDefault::Tokens(n)) => json!(n),
                None => Value::Null,
            },
        })
    }

    /// llama.cpp `default_generation_settings`: current builds nest the sampling values under
    /// `params`, older ones put them at the top level.
    fn from_llama_props(props: &Value) -> Self {
        let settings = &props["default_generation_settings"];
        let params = if settings["params"].is_object() {
            &settings["params"]
        } else {
            settings
        };
        Self {
            temperature: params["temperature"].as_f64().and_then(sampler),
            top_p: params["top_p"].as_f64().and_then(sampler),
            top_k: params["top_k"].as_u64(),
            min_p: params["min_p"].as_f64().and_then(sampler),
            output: params["n_predict"].as_i64().map(OutputDefault::from_count),
        }
    }

    /// Ollama `/api/show` `parameters`: one `name value` line per Modelfile `PARAMETER`.
    fn from_ollama_parameters(shown: &Value) -> Self {
        let mut defaults = Self::default();
        for line in shown["parameters"].as_str().unwrap_or_default().lines() {
            let mut parts = line.split_whitespace();
            let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
                continue;
            };
            let float = || value.parse::<f64>().ok().and_then(sampler);
            match name {
                "temperature" => defaults.temperature = float(),
                "top_p" => defaults.top_p = float(),
                "min_p" => defaults.min_p = float(),
                "top_k" => defaults.top_k = value.parse().ok(),
                "num_predict" => {
                    defaults.output = value.parse::<i64>().ok().map(OutputDefault::from_count)
                }
                _ => {}
            }
        }
        defaults
    }
}

/// A finite, nonnegative sampler value, rounded to four decimals: llama.cpp reports its `f32`
/// settings widened (`0.800000011920929`), which is not the value an operator set.
fn sampler(value: f64) -> Option<f64> {
    (value.is_finite() && value >= 0.0).then(|| (value * 10_000.0).round() / 10_000.0)
}

/// Template marker of the switch Qwen-style templates read from `enable_thinking`.
const THINKING_MARKER: &str = "enable_thinking";
/// Template marker of graded effort templates (e.g. Inkling, GPT-OSS) reading `reasoning_effort`.
const EFFORT_MARKER: &str = "reasoning_effort";

/// Whether a Jinja chat template keeps earlier turns' thinking unless told otherwise
/// (`preserve_thinking | default(true)`, as in Qwen4 templates).
fn template_preserves_thinking(template: &str) -> bool {
    let compact: String = template.chars().filter(|c| !c.is_whitespace()).collect();
    compact
        .to_ascii_lowercase()
        .contains("preserve_thinking|default(true)")
}

/// Draft models offered for one target at most.
const MAX_DRAFT_CANDIDATES: usize = 3;
/// Tokenizer files larger than this are not digested.
const MAX_TOKENIZER_BYTES: u64 = 64 * 1024 * 1024;

/// Facts for one route. `base_url: None` is Dial's own runtime, read from the model's files; any
/// other URL is asked over its native API when it is a loopback or private host (a hosted API is
/// never contacted). Successful answers are cached per `(base_url, model)`; a transport failure is
/// not, so a server that is still starting is asked again.
pub fn facts(
    provider: &str,
    model: &str,
    base_url: Option<&str>,
    token: Option<&str>,
    headers: &[RequestHeader],
) -> ServerFacts {
    let Some(base) = base_url else {
        return dial_runtime_facts(model);
    };
    cached(base, model, || {
        let resolved = resolve_headers(headers).ok()?;
        if provider == "lm-studio" {
            lm_studio_facts(base, model, token, &resolved)
        } else if provider == "ollama" {
            ollama_facts(base, model, token, &resolved)
        } else {
            llama_facts(base, token, &resolved)
        }
    })
}

/// Whether `model` is loaded in memory on the server at `base_url`. Ollama reports `/api/ps`, LM
/// Studio its native model instances (or legacy state), llama.cpp is loaded while it answers.
/// `None` when the server cannot tell.
pub fn model_loaded(
    provider: &str,
    model: &str,
    base_url: &str,
    token: Option<&str>,
    headers: &[RequestHeader],
) -> Option<bool> {
    let resolved = resolve_headers(headers).ok()?;
    match provider {
        "ollama" => {
            let running = local_get(base_url, "/api/ps", token, &resolved)?;
            Some(ollama_listed(&running["models"], model).is_some())
        }
        "lm-studio" => {
            if !catalog::valid_model_id(model) {
                return None;
            }
            let info = catalog::lmstudio_model_with_headers(base_url, model, token, &resolved)?;
            Some(info.loaded)
        }
        _ if catalog::is_llama_server(base_url, token, headers) => Some(true),
        _ => None,
    }
}

/// Unloads `model` from the Ollama server at `base_url`, freeing its memory now. Ollama documents
/// this as a request with `keep_alive: 0` and no prompt. Other servers have no unload this module
/// uses, so they return `Ok(false)` without a request. A failed Ollama request is an error.
pub fn unload(
    provider: &str,
    model: &str,
    base_url: &str,
    token: Option<&str>,
    headers: &[RequestHeader],
) -> Result<bool> {
    if provider != "ollama" {
        return Ok(false);
    }
    ensure!(!model.is_empty(), "no model to unload");
    let resolved = resolve_headers(headers)?;
    let body = json!({ "model": model, "keep_alive": 0 });
    ensure!(
        local_request(base_url, "/api/generate", Some(&body), token, &resolved).is_some(),
        "Ollama did not confirm unloading {model}"
    );
    Ok(true)
}

/// The context an Ollama model can take within the memory estimate: its attention layout from
/// `/api/show` `model_info` and its weight bytes from `/api/tags`, sized by
/// `local_fit::max_context` against this machine's memory. `None` when the server does not report
/// the layout or the size, or memory is unknown.
pub fn affordable_context(
    model: &str,
    base_url: &str,
    token: Option<&str>,
    headers: &[RequestHeader],
    kv_bits: Option<u8>,
) -> Option<u32> {
    let resolved = resolve_headers(headers).ok()?;
    let shown = local_request(
        base_url,
        "/api/show",
        Some(&json!({ "model": model })),
        token,
        &resolved,
    )?;
    let tags = local_get(base_url, "/api/tags", token, &resolved)?;
    let weights = ollama_listed(&tags["models"], model)?["size"]
        .as_u64()
        .filter(|bytes| *bytes > 0)?;
    affordable_from(&shown, weights, kv_bits, local_fit::physical_memory_bytes())
}

/// Smaller installed models with the same tokenizer as `model`, for speculative decoding. Only the
/// same format is compared (MLX with MLX, GGUF with GGUF); the tokenizer digests are content-based
/// (`tokenizer.json` vocabulary and merges, or the GGUF `tokenizer.ggml.tokens` array). Nearest
/// size first, at most three. Empty for hosted or unknown models.
pub fn draft_candidates(model: &str) -> Vec<String> {
    let pool: Vec<PathBuf> = catalog::local_model_entries(None)
        .into_iter()
        .map(|entry| PathBuf::from(entry.selection.model))
        .collect();
    draft_candidates_among(Path::new(model), &pool)
}

fn draft_candidates_among(model: &Path, pool: &[PathBuf]) -> Vec<String> {
    let Some(format) = local_format::detect(model) else {
        return Vec::new();
    };
    let Some(target) = Fingerprint::of(model, format) else {
        return Vec::new();
    };
    let mut smaller: Vec<(u64, &Path)> = pool
        .iter()
        .filter(|candidate| candidate.as_path() != model)
        .filter(|candidate| local_format::detect(candidate) == Some(format))
        .filter_map(|candidate| Some((weight_bytes(candidate, format)?, candidate.as_path())))
        .filter(|(weights, _)| *weights < target.weights)
        .collect();
    // Nearest size first: the largest smaller model is the closest to the target.
    smaller.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    smaller
        .into_iter()
        .filter(|(_, candidate)| {
            Fingerprint::of(candidate, format).is_some_and(|f| f.tokenizer == target.tokenizer)
        })
        .take(MAX_DRAFT_CANDIDATES)
        .map(|(_, candidate)| candidate.to_string_lossy().into_owned())
        .collect()
}

/// Facts of Dial's own runtime: the template in the model's files decides the thinking switch. A
/// GGUF model runs on a Dial-launched `llama-server`, whose slot layout is decided by the installed
/// binary (`server::dial_llama_slots`); MLX servers have no slots.
fn dial_runtime_facts(model: &str) -> ServerFacts {
    let path = Path::new(model);
    let format = local_format::detect(path);
    let template = match format {
        Some(LocalFormat::Gguf) => {
            local_format::gguf_info(path).and_then(|info| info.chat_template)
        }
        Some(LocalFormat::Mlx | LocalFormat::Exl3) => catalog::chat_template(path),
        _ => None,
    };
    let effort_caps = template.as_deref().and_then(EffortCaps::from_template);
    ServerFacts {
        native_tools: None,
        slots: (format == Some(LocalFormat::Gguf))
            .then(crate::llm::server::dial_llama_slots)
            .flatten(),
        preserves_thinking: template.as_deref().is_some_and(template_preserves_thinking),
        thinking_switch: template.map(|template| template.contains(THINKING_MARKER)),
        effort_caps,
        defaults: ServerDefaults::default(),
    }
}

/// llama.cpp `/props`: `total_slots` and the model's `chat_template`. A server that answers without
/// either is not llama.cpp, so no facts are returned for it.
fn llama_facts(
    base: &str,
    token: Option<&str>,
    headers: &ResolvedHeaders<'_>,
) -> Option<ServerFacts> {
    let props = local_get(base, "/props", token, headers)?;
    if props.get("total_slots").is_none() && props.get("default_generation_settings").is_none() {
        return None;
    }
    catalog::record_llama_props(base, &props);
    Some(ServerFacts {
        native_tools: catalog::LlamaProps::parse(&props).and_then(|p| p.native_tool_template),
        slots: props["total_slots"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0),
        thinking_switch: props["chat_template"]
            .as_str()
            .map(|template| template.contains(THINKING_MARKER)),
        effort_caps: EffortCaps::from_llama_props(&props),
        defaults: ServerDefaults::from_llama_props(&props),
        preserves_thinking: props["chat_template"]
            .as_str()
            .is_some_and(template_preserves_thinking),
    })
}

/// Ollama `/api/show`: `capabilities` (`"thinking"` is the switch Ollama's `think` field reads) and
/// the Modelfile `parameters`.
fn ollama_facts(
    base: &str,
    model: &str,
    token: Option<&str>,
    headers: &ResolvedHeaders<'_>,
) -> Option<ServerFacts> {
    let shown = local_request(
        base,
        "/api/show",
        Some(&json!({ "model": model })),
        token,
        headers,
    )?;
    let capabilities = shown["capabilities"].as_array()?;
    let has = |name: &str| capabilities.iter().any(|c| c.as_str() == Some(name));
    Some(ServerFacts {
        slots: None,
        thinking_switch: Some(has("thinking")),
        effort_caps: None,
        native_tools: Some(has("tools")),
        defaults: ServerDefaults::from_ollama_parameters(&shown),
        preserves_thinking: shown["template"]
            .as_str()
            .is_some_and(template_preserves_thinking),
    })
}

/// LM Studio native capability metadata. Public reasoning controls are not the template's
/// `enable_thinking` switch: keep that unknown rather than advertising the wrong request field.
fn lm_studio_facts(
    base: &str,
    model: &str,
    token: Option<&str>,
    headers: &ResolvedHeaders<'_>,
) -> Option<ServerFacts> {
    let known = catalog::lmstudio_models_with_headers(base, token, headers)?
        .into_iter()
        .find(|known| known.id == model)?;
    Some(ServerFacts {
        native_tools: known.native_tools,
        effort_caps: EffortCaps::from_lm_studio(&known.reasoning_options),
        // The API does not report this. This machine's files describe only a server running here.
        preserves_thinking: crate::llm::is_loopback_url(base)
            && (catalog::lmstudio_preserves_thinking(model)
                || catalog::resolve_local_model(model)
                    .ok()
                    .and_then(|path| catalog::chat_template(Path::new(&path)))
                    .is_some_and(|template| template_preserves_thinking(&template))),
        ..ServerFacts::default()
    })
}

/// The Ollama `/api/ps` or `/api/tags` row for `model`. Ollama's implicit `:latest` tag is ignored
/// on both sides, so `llama3` matches `llama3:latest`.
fn ollama_listed<'a>(rows: &'a Value, model: &str) -> Option<&'a Value> {
    let bare = |name: &str| name.strip_suffix(":latest").unwrap_or(name).to_owned();
    rows.as_array()?.iter().find(|row| {
        ["name", "model"].iter().any(|key| {
            row[*key]
                .as_str()
                .is_some_and(|name| bare(name) == bare(model))
        })
    })
}

/// The window `model` can take on this machine. Pure over the `/api/show` document so it can be
/// tested with a fixed memory size.
fn affordable_from(
    shown: &Value,
    weights: u64,
    kv_bits: Option<u8>,
    memory: Option<u64>,
) -> Option<u32> {
    let info = shown["model_info"].as_object()?;
    let arch = info.get("general.architecture")?.as_str()?;
    let number = |key: &str| info.get(&format!("{arch}.{key}")).and_then(Value::as_u64);
    let header = GgufInfo {
        architecture: Some(arch.to_owned()),
        context_length: number("context_length"),
        block_count: number("block_count"),
        head_count: number("attention.head_count"),
        head_count_kv: number("attention.head_count_kv"),
        embedding_length: number("embedding_length"),
        key_length: number("attention.key_length"),
        value_length: number("attention.value_length"),
        kv_lora_rank: number("attention.kv_lora_rank"),
        rope_dimension_count: number("rope.dimension_count"),
        full_attention_interval: number("full_attention_interval"),
        ..GgufInfo::default()
    };
    let layout = Architecture::from_gguf(&header)?;
    let tokens = local_fit::max_context(weights, &layout, kv_bits, memory);
    (tokens > 0).then(|| u32::try_from(tokens).unwrap_or(u32::MAX))
}

/// Fingerprint of a model for draft matching: weight bytes and the tokenizer digest.
struct Fingerprint {
    weights: u64,
    tokenizer: String,
}

impl Fingerprint {
    fn of(path: &Path, format: LocalFormat) -> Option<Self> {
        Some(Self {
            weights: weight_bytes(path, format)?,
            tokenizer: tokenizer_digest(path, format)?,
        })
    }
}

fn weight_bytes(path: &Path, format: LocalFormat) -> Option<u64> {
    match format {
        LocalFormat::Mlx | LocalFormat::Exl3 => local_fit::safetensors_bytes(path),
        LocalFormat::Gguf => local_format::gguf_weight_bytes(path),
        LocalFormat::Splash | LocalFormat::Muse => None,
    }
}

fn tokenizer_digest(path: &Path, format: LocalFormat) -> Option<String> {
    match format {
        LocalFormat::Mlx | LocalFormat::Exl3 => mlx_tokenizer_digest(path),
        LocalFormat::Gguf => local_format::gguf_tokenizer_digest(path),
        LocalFormat::Splash | LocalFormat::Muse => None,
    }
}
/// SHA-256 (lowercase hex) of an MLX checkpoint's `tokenizer.json` vocabulary, merges and added
/// tokens. Two checkpoints with the same digest encode text identically.
fn mlx_tokenizer_digest(dir: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let file = std::fs::File::open(dir.join("tokenizer.json")).ok()?;
    let bytes = crate::llm::read_within(file, MAX_TOKENIZER_BYTES)?;
    let tokenizer: Value = serde_json::from_slice(&bytes).ok()?;
    let model = &tokenizer["model"];
    let parts = json!([
        model.get("vocab")?,
        model.get("merges"),
        tokenizer.get("added_tokens")
    ]);
    let digest = Sha256::digest(serde_json::to_vec(&parts).ok()?);
    Some(crate::hex(&digest))
}

type FactsKey = (String, String);

static KNOWN: LazyLock<Mutex<BTreeMap<FactsKey, ServerFacts>>> = LazyLock::new(Default::default);

/// Forgets the facts learned for every base URL on `origin` (`scheme://host:port`): a test server
/// bound to a port an earlier one used is a different server.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn forget(origin: &str) {
    if let Ok(mut known) = KNOWN.lock() {
        known.retain(|(base, _), _| !crate::llm::same_origin(base, origin));
    }
}

/// Answers already learned for `(base_url, model)`. Only successful loads are stored.
fn cached(base: &str, model: &str, load: impl FnOnce() -> Option<ServerFacts>) -> ServerFacts {
    let key = (base.trim_end_matches('/').to_owned(), model.to_owned());
    if let Some(known) = KNOWN.lock().ok().and_then(|known| known.get(&key).copied()) {
        return known;
    }
    match load() {
        Some(facts) => {
            if let Ok(mut known) = KNOWN.lock() {
                known.insert(key, facts);
            }
            facts
        }
        None => ServerFacts::default(),
    }
}

/// GET on a local server's native API; `None` for hosted hosts, failures and non-success replies.
fn local_get(
    base_url: &str,
    path: &str,
    token: Option<&str>,
    headers: &ResolvedHeaders<'_>,
) -> Option<Value> {
    catalog::local_get(base_url, path, token, headers)
}

/// JSON POST on a local server's native API; `None` for hosted hosts, failures and non-success replies.
fn local_request(
    base_url: &str,
    path: &str,
    body: Option<&Value>,
    token: Option<&str>,
    headers: &ResolvedHeaders<'_>,
) -> Option<Value> {
    catalog::local_request(base_url, path, body, token, headers)
}

#[cfg(test)]
mod tests;
