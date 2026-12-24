//! Weight inspection and evaluation-gated weight edits of Dial-owned local MLX models.
//!
//! One owner for every surface (`dial weights`, `/weights`, the `model_weights` tool and the
//! dashboard): requests are validated here, run by the Python worker (`runtimes/python/dial_weights.py`)
//! and the latest result per operation is stored under `<state>/weights/`. Inspections never write
//! model files. Edits ([`edits`]) write a new model copy under the state directory and never touch
//! the base model; a copy becomes the project's model only after its own held-out evaluation
//! passes. Results never contain prompt text; answer text appears only as the bounded `tail` a
//! generation asks for.
use crate::config::paths::Layout;
use crate::config::types::Config;
use crate::learn::{control, worker};
use crate::llm::local_format::{self, LocalFormat};
use crate::platform::atomic::{private_dir, read_private, write_private};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub use edits::{
    MAX_BUDGET, MIN_EVALUATION_CASES, ModelSwitch, combine, create_experiment, evaluate,
    experiment, promotion, reversion,
};
pub use guide::{PRESETS, cases_from_messages, expand_goal, next_steps};
pub use history::{MAX_RUNS, compare_analyses, history, prune, show_run};

/// Mirrors the worker's limits so callers learn about a bad request before a model loads.
const MAX_PAIRS: usize = 64;
const MAX_CASES: usize = 16;
const MAX_PREFIX: usize = 512;
const MAX_LAYER: u64 = 1024;
const MAX_GENERATE_CASES: usize = 32;
const MAX_NEW_TOKENS: u64 = 4096;
const MAX_TAIL: u64 = 400;
const MAX_EDIT_LAYERS: usize = 16;
const MAX_EDIT_COLUMNS: u64 = 4096;
const MAX_EDIT_CHANGES: usize = 32;
const MAX_EDIT_INDICES: usize = 4096;
const MAX_EDIT_SCALE: f64 = 4.0;
const MAX_DOSES: usize = 5;
const MAX_ATTRIBUTION_ROWS: usize = 100;
const MAX_NEUTRAL_CASES: usize = 8;
/// Most tokens a direction `span` selects before its anchor.
const MAX_SPAN: u64 = 1024;
/// Stored and returned tensor rows; per-layer aggregates always cover the whole checkpoint.
const MAX_TENSOR_ROWS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Checkpoint layout and parameter counts from safetensors headers (no model load).
    Map,
    /// Per-tensor and per-layer weight statistics, read lazily (no forward pass).
    Stats,
    /// Per-layer activation contrast for matched response pairs.
    Activations,
    /// Answer-loss change with each layer, or each head of one layer, ablated.
    Trace,
    /// Greedy answers per case: length, token-limit hits, repetition and response checks.
    Generate,
    /// Per-layer unit direction between unwanted and wanted answers, saved for an edit.
    Direction,
    /// A new model copy with a saved direction projected out of chosen layers' MLP outputs.
    Edit,
    /// Score an edit in memory at one or more strengths (answer loss and drift on neutral
    /// answers) without writing a model copy.
    Try,
    /// Rank attention heads and MLP neurons by how strongly they support given answers.
    Attribute,
    /// An atlas of what each layer, attention head and neuron does, from built-in probe text.
    Analyze,
    /// Bounded case-specific layer-output interventions with an intact restoration check.
    Investigate,
    /// KV-prefixed window replay and pivot diagnosis of a captured loop or wandering trace.
    DiagnoseLoop,
}

impl Operation {
    pub const ALL: [Self; 12] = [
        Self::Map,
        Self::Stats,
        Self::Activations,
        Self::Trace,
        Self::Generate,
        Self::Direction,
        Self::Edit,
        Self::Try,
        Self::Attribute,
        Self::Analyze,
        Self::Investigate,
        Self::DiagnoseLoop,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Stats => "stats",
            Self::Activations => "activations",
            Self::Trace => "trace",
            Self::Generate => "generate",
            Self::Direction => "direction",
            Self::Edit => "edit",
            Self::Try => "try",
            Self::Attribute => "attribute",
            Self::Analyze => "analyze",
            Self::Investigate => "investigate",
            Self::DiagnoseLoop => "diagnose_loop",
        }
    }

    pub fn parse(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|op| op.name() == name)
            .with_context(|| {
                format!(
                    "unknown weights operation {name:?}; expected map, stats, analyze, investigate, diagnose_loop, activations, trace, generate, direction, edit, try or attribute"
                )
            })
    }

    /// Whether the operation loads the model and runs forward passes.
    pub fn loads_model(self) -> bool {
        matches!(
            self,
            Self::Activations
                | Self::Trace
                | Self::Generate
                | Self::Direction
                | Self::Try
                | Self::Attribute
                | Self::Analyze
                | Self::Investigate
                | Self::DiagnoseLoop
        )
    }

    /// Whether the operation belongs to an experiment, whose budget it is charged against.
    pub fn budgeted(self) -> bool {
        matches!(
            self,
            Self::Generate | Self::Direction | Self::Edit | Self::Try | Self::Attribute
        )
    }
}

/// The model weight work acts on: `[weights] model` when set (so a hosted main model can drive
/// edits to a different local model), otherwise the main model.
pub fn target_name(config: &Config) -> &str {
    if config.weights.model.is_empty() {
        &config.model
    } else {
        &config.weights.model
    }
}

/// The local MLX checkpoint directory for the target model, or why it cannot be inspected.
pub fn target(config: &Config) -> Result<PathBuf> {
    ensure!(
        !config.weights.model.is_empty()
            || (config.endpoint.is_none() && config.provider.as_deref().is_none_or(|p| p == "mlx")),
        "the main model is hosted or external and exposes no weights; set `weights.model` to a Dial-owned local MLX model to edit it from this session"
    );
    let resolved = PathBuf::from(crate::llm::catalog::resolve_local_model(target_name(
        config,
    ))?);
    if local_format::gguf_file(&resolved).is_some() {
        bail!(
            "GGUF models are not supported yet; weight inspection reads MLX safetensors checkpoints"
        );
    }
    ensure!(
        local_format::detect(&resolved) == Some(LocalFormat::Mlx),
        "{} is not an MLX checkpoint (config.json with safetensors)",
        resolved.display()
    );
    Ok(resolved)
}

/// Validate the target and enable the tool in this session's runtime settings only.
pub fn enable_improvement(config: &mut Config) -> Result<()> {
    target(config)?;
    if !config
        .integrations
        .iter()
        .any(|name| name == "model_weights")
    {
        config.integrations.push("model_weights".into());
    }
    Ok(())
}

/// A name for an experiment, direction or edit; it names a file under `<state>/weights/`.
fn valid_name(name: &str, what: &str) -> Result<String> {
    ensure!(
        name.len() <= 64
            && name
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "{what} name must be 1-64 letters, digits, '-' or '_', starting with a letter or digit"
    );
    Ok(name.to_owned())
}

fn name(value: Option<&Value>, what: &str) -> Result<String> {
    let name = value
        .and_then(Value::as_str)
        .with_context(|| format!("{what} name is required"))?;
    valid_name(name, what)
}

/// 1–`max` `{messages}` conversations under `key`, each ending in a `last` turn.
fn conversations<'a>(
    value: Option<&'a Value>,
    key: &str,
    max: usize,
    last: &str,
) -> Result<&'a Vec<Value>> {
    let list = value.and_then(Value::as_array).with_context(|| {
        format!("`{key}` must be an array of {{messages}} conversations ending in the {last} turn")
    })?;
    ensure!(
        (1..=max).contains(&list.len()),
        "`{key}` needs 1–{max} conversations"
    );
    for (number, item) in list.iter().enumerate() {
        ensure!(
            item["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .is_some_and(|message| message["role"] == last),
            "{key} {number} must end with the {last} turn"
        );
    }
    Ok(list)
}

/// Validate operation-specific input and return only the fields the worker reads. Direction and
/// edit requests also keep their `name` (and the edit its `direction` name); [`run`] turns those
/// into state-directory paths.
pub fn arguments(op: Operation, input: &Value) -> Result<Value> {
    ensure!(
        input.is_null() || input.is_object(),
        "weights input must be a JSON object"
    );
    let field = |key: &str| input.get(key).filter(|value| !value.is_null());
    let mut out = json!({});
    match op {
        Operation::Map | Operation::Analyze => {}
        Operation::Investigate => {
            let budget = field("budget")
                .map_or(Some(24), Value::as_u64)
                .filter(|n| (3..=256).contains(n))
                .context("investigate budget must be 3–256 single-case forward passes")?;
            out["budget"] = json!(budget);
            let cases = if field("cases").is_some() {
                let cases = conversations(field("cases"), "cases", MAX_CASES, "assistant")?;
                out["cases"] = json!(cases);
                cases.len()
            } else {
                4
            };
            let layers = if let Some(value) = field("layers") {
                let layers = value.as_array().context("layers must be an array")?;
                ensure!(
                    (1..=16).contains(&layers.len())
                        && layers
                            .iter()
                            .all(|v| v.as_u64().is_some_and(|n| n < MAX_LAYER))
                        && layers
                            .iter()
                            .filter_map(Value::as_u64)
                            .collect::<BTreeSet<_>>()
                            .len()
                            == layers.len(),
                    "investigate layers must be 1–16 distinct zero-based indices"
                );
                out["layers"] = json!(layers);
                layers.len()
            } else {
                1
            };
            ensure!(
                (cases * (layers + 2)) as u64 <= budget,
                "investigate budget must cover every case for baseline, selected layers and restoration"
            );
        }
        Operation::DiagnoseLoop => {
            if let (Some(prompt), Some(generated)) =
                (field("prompt_tokens"), field("generated_tokens"))
            {
                let prompt = prompt
                    .as_array()
                    .context("prompt_tokens must be an array of token IDs")?;
                let generated = generated
                    .as_array()
                    .context("generated_tokens must be an array of token IDs")?;
                ensure!(
                    !prompt.is_empty()
                        && generated.len() >= 2
                        && prompt.iter().all(Value::is_u64)
                        && generated.iter().all(Value::is_u64),
                    "prompt_tokens (1+) and generated_tokens (2+) must be non-negative integer arrays"
                );
                out["prompt_tokens"] = json!(prompt);
                out["generated_tokens"] = json!(generated);
            } else {
                let messages = field("messages")
                    .and_then(Value::as_array)
                    .filter(|list| !list.is_empty())
                    .context(
                        "diagnose_loop needs either prompt_tokens+generated_tokens or messages+reply",
                    )?;
                let reply = field("reply")
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                    .context("diagnose_loop needs a non-empty `reply` string")?;
                out["messages"] = json!(messages);
                out["reply"] = json!(reply);
                if let Some(tools) = field("tools") {
                    out["tools"] = tools.clone();
                }
            }
            if let Some(window) = field("window") {
                let window = window
                    .as_u64()
                    .filter(|n| (16..=2048).contains(n))
                    .context("window must be 16–2048")?;
                out["window"] = json!(window);
            }
            if let Some(top) = field("top") {
                let top = top
                    .as_u64()
                    .filter(|n| (1..=MAX_ATTRIBUTION_ROWS as u64).contains(n))
                    .context("top must be 1–100")?;
                out["top"] = json!(top);
            }
            if let Some(explain) = field("explain") {
                out["explain"] = json!(explain.as_bool().context("explain must be true or false")?);
            }
            if let Some(attribute) = field("attribute") {
                out["attribute"] = json!(
                    attribute
                        .as_bool()
                        .context("attribute must be true or false")?
                );
            }
            if let Some(pivots) = field("pivots") {
                let list = pivots
                    .as_array()
                    .context("pivots must be an array of regex strings")?;
                ensure!(
                    (1..=32).contains(&list.len())
                        && list
                            .iter()
                            .all(|v| v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128)),
                    "pivots must be 1–32 non-empty regex strings"
                );
                out["pivots"] = json!(list);
            }
            if let Some(bits) = field("compare_kv_bits") {
                let bits = bits
                    .as_u64()
                    .filter(|n| matches!(n, 2 | 3 | 4 | 6 | 8))
                    .context("compare_kv_bits must be one of 2, 3, 4, 6, 8")?;
                out["compare_kv_bits"] = json!(bits);
            }
            if field("neutral").is_some() {
                out["neutral"] = json!(conversations(
                    field("neutral"),
                    "neutral",
                    MAX_NEUTRAL_CASES,
                    "assistant"
                )?);
            }
        }
        Operation::Stats => {
            if let Some(prefix) = field("prefix") {
                let prefix = prefix.as_str().context("prefix must be a string")?;
                ensure!(
                    prefix.chars().count() <= MAX_PREFIX,
                    "prefix must be at most {MAX_PREFIX} characters"
                );
                out["prefix"] = json!(prefix);
            }
        }
        Operation::Activations => {
            let pairs = field("pairs").and_then(Value::as_array).context(
                "activations need a `pairs` array of {positive, negative} message lists",
            )?;
            ensure!(
                (1..=MAX_PAIRS).contains(&pairs.len()),
                "activations need 1–{MAX_PAIRS} contrast pairs"
            );
            for (number, pair) in pairs.iter().enumerate() {
                ensure!(
                    pair["positive"].is_array() && pair["negative"].is_array(),
                    "pair {number} needs `positive` and `negative` message lists"
                );
            }
            out["pairs"] = json!(pairs);
        }
        Operation::Trace => {
            let cases = field("cases").and_then(Value::as_array).context(
                "trace needs a `cases` array of {messages} ending in an assistant answer",
            )?;
            ensure!(
                (1..=MAX_CASES).contains(&cases.len()),
                "trace needs 1–{MAX_CASES} cases"
            );
            for (number, case) in cases.iter().enumerate() {
                ensure!(
                    case["messages"]
                        .as_array()
                        .and_then(|messages| messages.last())
                        .is_some_and(|last| last["role"] == "assistant"),
                    "case {number} must end with the assistant answer to score"
                );
            }
            out["cases"] = json!(cases);
            let mode = field("mode").map_or(Some("layers"), Value::as_str);
            match mode {
                Some("layers") => {
                    if let Some(layers) = field("layers") {
                        let layers = layers
                            .as_array()
                            .filter(|layers| !layers.is_empty())
                            .context("layers must be a non-empty array of layer indices")?;
                        ensure!(
                            layers
                                .iter()
                                .all(|layer| layer.as_u64().is_some_and(|n| n < MAX_LAYER)),
                            "layers must be zero-based indices"
                        );
                        out["layers"] = json!(layers);
                    }
                    out["mode"] = json!("layers");
                }
                Some("heads") => {
                    let layer = field("layer")
                        .and_then(Value::as_u64)
                        .filter(|&n| n < MAX_LAYER)
                        .context("heads mode needs a zero-based `layer`")?;
                    out["mode"] = json!("heads");
                    out["layer"] = json!(layer);
                }
                _ => bail!("mode must be layers or heads"),
            }
        }
        Operation::Generate => {
            out["cases"] = json!(conversations(
                field("cases"),
                "cases",
                MAX_GENERATE_CASES,
                "user"
            )?);
            if let Some(limit) = field("max_tokens") {
                let limit = limit
                    .as_u64()
                    .filter(|n| (1..=MAX_NEW_TOKENS).contains(n))
                    .with_context(|| format!("max_tokens must be 1–{MAX_NEW_TOKENS}"))?;
                out["max_tokens"] = json!(limit);
            }
            if let Some(tail) = field("tail") {
                let tail = tail
                    .as_u64()
                    .filter(|&n| n <= MAX_TAIL)
                    .with_context(|| format!("tail must be 0–{MAX_TAIL} characters"))?;
                out["tail"] = json!(tail);
            }
        }
        Operation::Direction => {
            out["positive"] = json!(conversations(
                field("positive"),
                "positive",
                MAX_PAIRS,
                "assistant"
            )?);
            if let Some(span) = field("span") {
                let last = span["last"]
                    .as_u64()
                    .filter(|n| (1..=MAX_SPAN).contains(n))
                    .with_context(|| format!("span needs `last`: 1–{MAX_SPAN} tokens"))?;
                let before = span["before"].as_str().unwrap_or("answer_end");
                ensure!(
                    matches!(before, "answer_end" | "think_end")
                        && span.as_object().is_some_and(|fields| fields
                            .keys()
                            .all(|key| key == "last" || key == "before")),
                    "span must be {{last, before?}} with before answer_end or think_end"
                );
                out["span"] = json!({"last": last, "before": before});
            }
            match field("negative") {
                Some(negative) => {
                    out["negative"] = json!(conversations(
                        Some(negative),
                        "negative",
                        MAX_PAIRS,
                        "assistant"
                    )?);
                }
                None => ensure!(
                    out.get("span").is_some(),
                    "direction needs `negative` conversations, or a `span` to contrast with the rest of the positive answers"
                ),
            }
            let site = field("site").map_or(Some("mlp"), Value::as_str);
            ensure!(
                matches!(site, Some("mlp" | "residual")),
                "site must be mlp or residual"
            );
            out["site"] = json!(site);
            out["name"] = json!(name(field("name"), "direction")?);
        }
        Operation::Edit => {
            out["name"] = json!(name(field("name"), "edit")?);
            edit_fields(input, &mut out)?;
        }
        Operation::Attribute => {
            out["cases"] = json!(conversations(
                field("cases"),
                "cases",
                MAX_CASES,
                "assistant"
            )?);
            if let Some(wanted) = field("wanted") {
                out["wanted"] = json!(conversations(
                    Some(wanted),
                    "wanted",
                    MAX_CASES,
                    "assistant"
                )?);
            }
            if let Some(neutral) = field("neutral") {
                out["neutral"] = json!(conversations(
                    Some(neutral),
                    "neutral",
                    MAX_NEUTRAL_CASES,
                    "assistant"
                )?);
            }
            if let Some(focus) = field("focus") {
                let focus = focus
                    .as_str()
                    .filter(|focus| matches!(*focus, "answer" | "repeats"))
                    .context("focus must be answer or repeats")?;
                out["focus"] = json!(focus);
            }
            if let Some(explain) = field("explain") {
                out["explain"] = json!(explain.as_bool().context("explain must be true or false")?);
            }
            if let Some(attribute) = field("attribute") {
                out["attribute"] = json!(
                    attribute
                        .as_bool()
                        .context("attribute must be true or false")?
                );
            }
            if let Some(top) = field("top") {
                let top = top
                    .as_u64()
                    .filter(|n| (1..=MAX_ATTRIBUTION_ROWS as u64).contains(n))
                    .with_context(|| format!("top must be 1–{MAX_ATTRIBUTION_ROWS}"))?;
                out["top"] = json!(top);
            }
        }
        Operation::Try => {
            out["cases"] = json!(conversations(
                field("cases"),
                "cases",
                MAX_CASES,
                "assistant"
            )?);
            if let Some(neutral) = field("neutral") {
                out["neutral"] = json!(conversations(
                    Some(neutral),
                    "neutral",
                    MAX_NEUTRAL_CASES,
                    "assistant"
                )?);
            }
            if let Some(doses) = field("doses") {
                let doses = doses
                    .as_array()
                    .filter(|doses| {
                        (1..=MAX_DOSES).contains(&doses.len())
                            && doses
                                .iter()
                                .all(|d| d.as_f64().is_some_and(|d| d > 0.0 && d <= 2.0))
                    })
                    .with_context(|| {
                        format!("doses must be 1–{MAX_DOSES} numbers in (0, 2]; 1 is the edit as specified")
                    })?;
                out["doses"] = json!(doses);
            }
            edit_fields(input, &mut out)?;
        }
    }
    Ok(out)
}

/// The fields that describe an edit, shared by `edit` and `try`: its method and either the
/// direction, layers, columns and alpha of a projection or the `changes` of a direct scaling.
fn edit_fields(input: &Value, out: &mut Value) -> Result<()> {
    let field = |key: &str| input.get(key).filter(|value| !value.is_null());
    if let Some(allow) = field("allow_noisy") {
        out["allow_noisy"] = json!(
            allow
                .as_bool()
                .context("allow_noisy must be true or false")?
        );
    }
    let method = match field("method").map_or(Some("project_out"), Value::as_str) {
        Some(method @ ("project_out" | "add")) => method,
        Some("scale") => {
            out["method"] = json!("scale");
            out["changes"] = scale_changes(field("changes"))?;
            return Ok(());
        }
        Some("steering") => return steering_fields(input, out),
        _ => bail!("method must be project_out, add, scale or steering"),
    };
    out["method"] = json!(method);
    out["direction"] = json!(name(field("direction"), "direction")?);
    let layers = field("layers")
        .and_then(Value::as_array)
        .map(|layers| {
            layers
                .iter()
                .map(|layer| layer.as_u64().filter(|&n| n < MAX_LAYER))
                .collect::<Option<Vec<_>>>()
        })
        .context("edit needs `layers`: zero-based layer indices")?
        .context("layers must be zero-based indices")?;
    ensure!(
        (1..=MAX_EDIT_LAYERS).contains(&layers.len())
            && layers.iter().collect::<BTreeSet<_>>().len() == layers.len(),
        "edit needs 1–{MAX_EDIT_LAYERS} distinct layers"
    );
    out["layers"] = json!(layers);
    if let Some(columns) = field("columns") {
        ensure!(
            method == "project_out",
            "columns applies only to method project_out"
        );
        let columns = columns
            .as_u64()
            .filter(|n| (1..=MAX_EDIT_COLUMNS).contains(n))
            .with_context(|| format!("columns must be 1–{MAX_EDIT_COLUMNS}"))?;
        out["columns"] = json!(columns);
    }
    if let Some(alpha) = field("alpha") {
        let alpha = alpha
            .as_f64()
            .filter(|a| a.is_finite() && *a > 0.0 && *a <= 2.0)
            .context("alpha must be in (0, 2]")?;
        out["alpha"] = json!(alpha);
    }
    Ok(())
}

/// Optional row or column indices of a `scale` change: 1–[`MAX_EDIT_INDICES`] non-negative integers.
fn indices(change: &Value, key: &str, tensor: &str) -> Result<Option<Value>> {
    let Some(list) = change.get(key).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let list = list
        .as_array()
        .filter(|list| {
            (1..=MAX_EDIT_INDICES).contains(&list.len()) && list.iter().all(Value::is_u64)
        })
        .with_context(|| {
            format!("{tensor}: `{key}` must be 1–{MAX_EDIT_INDICES} non-negative integers")
        })?;
    Ok(Some(json!(list)))
}

/// Validate the `changes` of a direct `scale` edit: distinct exact tensor names, each multiplied
/// by a finite factor, optionally on chosen rows or columns only. The worker checks the names and
/// indices against the model's own tensors.
fn scale_changes(value: Option<&Value>) -> Result<Value> {
    let list = value.and_then(Value::as_array).with_context(|| {
        "a scale edit needs `changes`: [{tensor, scale, rows?, columns?}] with exact tensor names"
    })?;
    ensure!(
        (1..=MAX_EDIT_CHANGES).contains(&list.len()),
        "a scale edit needs 1–{MAX_EDIT_CHANGES} changes"
    );
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();
    for change in list {
        let scale_of = |label: &str| {
            change["scale"]
                .as_f64()
                .filter(|scale| scale.is_finite() && scale.abs() <= MAX_EDIT_SCALE)
                .with_context(|| {
                    format!(
                        "{label}: `scale` must be a number in [-{MAX_EDIT_SCALE}, {MAX_EDIT_SCALE}]"
                    )
                })
        };
        if change.get("tensor").is_none_or(Value::is_null) {
            // A semantic selector: one layer's attention heads or MLP neurons, as `attribute` reports them.
            let layer = change["layer"]
                .as_u64()
                .filter(|&n| n < MAX_LAYER)
                .context(
                    "a change needs an exact `tensor` name, or a `layer` with `heads`, `neurons`, `experts` or `shared_expert`",
                )?;
            let label = format!("layer {layer}");
            // Exactly one selector: attention heads or MLP neurons (dense layers), MoE experts
            // (routed expert down_proj entries), or the layer's shared expert.
            let key = match (
                change.get("heads"),
                change.get("neurons"),
                change.get("experts"),
                change.get("shared_expert"),
            ) {
                (Some(_), None, None, None) => "heads",
                (None, Some(_), None, None) => "neurons",
                (None, None, Some(_), None) => "experts",
                (None, None, None, Some(Value::Bool(true))) => "shared_expert",
                _ => bail!(
                    "{label}: give exactly one of `heads`, `neurons`, `experts` or `shared_expert: true`"
                ),
            };
            ensure!(
                seen.insert(format!("{layer}/{key}")),
                "{label} {key} appear in more than one change"
            );
            ensure!(
                change.get("rows").is_none() && change.get("columns").is_none(),
                "{label}: `rows` and `columns` belong to a change with a `tensor`"
            );
            if key == "shared_expert" {
                changes.push(
                    json!({"layer": layer, "shared_expert": true, "scale": scale_of(&label)?}),
                );
                continue;
            }
            let list = change[key]
                .as_array()
                .filter(|list| {
                    (1..=MAX_EDIT_INDICES).contains(&list.len()) && list.iter().all(Value::is_u64)
                })
                .with_context(|| {
                    format!("{label}: `{key}` must be 1–{MAX_EDIT_INDICES} non-negative integers")
                })?;
            changes.push(json!({"layer": layer, key: list, "scale": scale_of(&label)?}));
            continue;
        }
        let tensor = change["tensor"]
            .as_str()
            .filter(|name| !name.is_empty() && name.chars().count() <= MAX_PREFIX)
            .context("every change needs an exact `tensor` name")?;
        ensure!(
            seen.insert(tensor.to_owned()),
            "{tensor} appears in more than one change"
        );
        let mut entry = json!({"tensor": tensor, "scale": scale_of(tensor)?});
        for key in ["rows", "columns"] {
            if let Some(list) = indices(change, key, tensor)? {
                entry[key] = list;
            }
        }
        changes.push(entry);
    }
    Ok(json!(changes))
}

/// Where results, progress and the job lock live.
pub fn directory(config: &Config) -> PathBuf {
    config.state_dir.join("weights")
}

fn result_path(config: &Config, op: Operation) -> PathBuf {
    directory(config).join(format!("{}.json", op.name()))
}

fn progress_path(config: &Config) -> PathBuf {
    directory(config).join("progress.json")
}

struct JobLock(std::fs::File);

impl Drop for JobLock {
    fn drop(&mut self) {
        // Concurrent spawning can inherit the descriptor until exec; end this job's
        // lock explicitly so those copies cannot keep a finished job looking active.
        let _ = std::fs::File::unlock(&self.0);
    }
}

/// The project's weights job lock: one job (or ledger change) at a time.
fn lock(config: &Config) -> Result<JobLock> {
    let dir = directory(config);
    private_dir(&dir)?;
    let lock = control::lock_file(&dir.join("job.lock"))?;
    std::fs::File::try_lock(&lock)
        .map_err(std::io::Error::from)
        .context("another weights job is running for this project")?;
    Ok(JobLock(lock))
}

/// Run `work` holding the job lock and, from the CLI (`layout`), foreground compute. An
/// interactive session already holds that compute lock and passes `None`.
fn job<T>(
    config: &Config,
    layout: Option<&Layout>,
    cancel: &AtomicBool,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _lock = lock(config)?;
    let _compute = match layout {
        Some(layout) if config.compute_locks => {
            let lock = control::compute_lock_cancellable(layout, || cancel.load(Ordering::SeqCst))?;
            Some(lock.context("weights job cancelled while waiting for compute")?)
        }
        _ => None,
    };
    let result = work();
    let _ = std::fs::remove_file(progress_path(config));
    result
}

/// One worker call for `model`; the caller holds the job lock.
fn call_worker(
    config: &Config,
    model: &Path,
    op: Operation,
    request: Value,
    adapter: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<Value> {
    call_worker_named(config, model, op.name(), request, adapter, cancel)
}

/// [`call_worker`] for a worker operation `weights_<name>` that is not an [`Operation`].
fn call_worker_named(
    config: &Config,
    model: &Path,
    name: &str,
    mut request: Value,
    adapter: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<Value> {
    let progress = progress_path(config);
    write_private(
        &progress,
        json!({"phase": "starting", "op": name})
            .to_string()
            .as_bytes(),
    )?;
    request["op"] = json!(format!("weights_{name}"));
    request["model"] = json!(model);
    request["progress"] = json!(progress);
    if let Some(adapter) = adapter {
        request["adapter"] = json!(adapter);
    }
    let response = worker::call_user_requested(config, &request, Some(cancel))?;
    if let Some(message) = response["error"].as_str() {
        bail!("{name}: {message}");
    }
    Ok(response)
}

/// The fields of a `steering` edit: a steering bundle and the records it was measured on (absolute
/// paths), the strength to fold in and an optional ridge for the rank-1 solve.
fn steering_fields(input: &Value, out: &mut Value) -> Result<()> {
    let field = |key: &str| input.get(key).filter(|value| !value.is_null());
    out["method"] = json!("steering");
    for key in ["bundle", "data"] {
        let path = field(key)
            .and_then(Value::as_str)
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .with_context(|| format!("a steering edit needs `{key}`: an absolute path"))?;
        out[key] = json!(path);
    }
    let strength = field("strength")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0 && *s <= 10000.0)
        .context("strength must be in (0, 10000]")?;
    out["strength"] = json!(strength);
    if let Some(ridge) = field("ridge") {
        let ridge = ridge
            .as_f64()
            .filter(|r| r.is_finite() && *r > 0.0)
            .context("ridge must be a positive number")?;
        out["ridge"] = json!(ridge);
    }
    Ok(())
}

/// Run one operation and store it as the latest result for its operation.
///
/// `layout` is the CLI's: the job then joins foreground compute (a shared `compute.lock` that
/// background training yields to). An interactive session already holds that lock and passes
/// `None`. One weights job runs per project at a time. Generate, direction and edit runs name an
/// `experiment`, whose budget is charged before the worker starts.
pub fn run(
    config: &Config,
    layout: Option<&Layout>,
    op: Operation,
    input: &Value,
    adapter: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<Value> {
    let model = target(config)?;
    let mut request = arguments(op, input)?;
    let experiment = match input.get("experiment").filter(|value| !value.is_null()) {
        Some(value) => Some(name(Some(value), "experiment")?),
        None if op.budgeted() => bail!(
            "{} runs belong to an experiment; pass `experiment` (create one with `dial weights experiment NAME --budget N`)",
            op.name()
        ),
        None => None,
    };
    let adapter = adapter
        .map(std::fs::canonicalize)
        .transpose()
        .context("adapter must exist locally")?;
    ensure!(
        adapter.as_ref().is_none_or(|path| path.is_dir()),
        "adapter must be a directory"
    );
    let explainer = if matches!(op, Operation::Analyze) {
        explainer::selected(config, input)?
    } else {
        None
    };
    if explainer.is_some() {
        request["explainer"] = json!("external");
    }
    job(config, layout, cancel, move || {
        let created = edits::prepare(config, op, &mut request, experiment.as_deref())?;
        let charged = experiment
            .as_deref()
            .map(|name| edits::charge(config, name, op, &request))
            .transpose()?;
        let mut value = call_worker(config, &model, op, request, adapter.as_deref(), cancel)?;
        if let Some((selection, explainer_config)) = &explainer
            && value.get("explanation_requests").is_some()
        {
            value = explained(config, &model, selection, explainer_config, value, cancel)?;
        }
        let mut value = bounded(value);
        value["created_at"] = json!(crate::learn::control::now());
        if let Some(charged) = charged {
            value["experiment"] = charged;
        }
        if let (Some(created), Some(experiment)) = (created, experiment.as_deref()) {
            edits::record(config, created, experiment, &model, &value)?;
        }
        let id = history::keep(config, &mut value)?;
        if let Some(experiment) = experiment.as_deref().filter(|_| op.budgeted()) {
            edits::link_run(config, experiment, op, &id)?;
        }
        write_private(&result_path(config, op), value.to_string().as_bytes())?;
        Ok(value)
    })
}

/// Has `explainer` describe and rate the parts in an analyze result's `explanation_requests`, then
/// has the worker score the answers and rewrite the summary (no model load).
fn explained(
    config: &Config,
    model: &Path,
    selection: &crate::llm::model_config::ModelSelection,
    explainer: &Config,
    result: Value,
    cancel: &AtomicBool,
) -> Result<Value> {
    let progress = progress_path(config);
    let phase = format!("{} is explaining the parts", selection.display_name());
    let (answers, note) = explainer::answer(explainer, &result, cancel, &|done, total| {
        let _ = write_private(
            &progress,
            json!({"phase": phase, "completed": done, "total": total})
                .to_string()
                .as_bytes(),
        );
    });
    let request = json!({
        "result": result,
        "answers": answers,
        "explainer": format!("{}/{}", selection.provider, selection.model),
        "note": note,
    });
    call_worker_named(config, model, "explained", request, None, cancel)
}

/// Keep stored and returned results bounded: the per-tensor list is capped, aggregates are not.
pub fn bounded(mut value: Value) -> Value {
    if let Some(rows) = value.get_mut("tensors").and_then(Value::as_array_mut)
        && rows.len() > MAX_TENSOR_ROWS
    {
        let total = rows.len();
        rows.truncate(MAX_TENSOR_ROWS);
        value["tensors_total"] = json!(total);
        value["tensors_truncated"] = json!(true);
    }
    value
}

fn stored(path: &Path) -> Result<Option<Value>> {
    if !path.parent().is_some_and(Path::is_dir) {
        return Ok(None);
    }
    read_private(path)?
        .map(|bytes| {
            serde_json::from_slice(&bytes).context("stored weights result is invalid JSON")
        })
        .transpose()
}

/// The latest stored result of `op`, if any.
pub fn latest(config: &Config, op: Operation) -> Result<Option<Value>> {
    stored(&result_path(config, op))
}

/// The latest result of each operation and evaluation (null when absent), the edited copies and
/// any running job's progress.
pub fn status(config: &Config) -> Value {
    let mut out = json!({"model": target_name(config)});
    out["target"] = match target(config) {
        Ok(path) => json!({"path": path}),
        Err(error) => json!({"unsupported": format!("{error:#}")}),
    };
    for op in Operation::ALL {
        out[op.name()] = latest(config, op).ok().flatten().unwrap_or(Value::Null);
    }
    out["evaluate"] = stored(&edits::evaluation_path(config))
        .ok()
        .flatten()
        .unwrap_or(Value::Null);
    out["edits"] = json!(edits::summaries(config));
    out["experiments"] = json!(edits::experiments(config));
    out["runs"] = json!(history::recent(config));
    out["progress"] = stored(&progress_path(config))
        .ok()
        .flatten()
        .unwrap_or(Value::Null);
    out["knowledge"] = match knowledge::stored_report(config) {
        Ok(value) => value,
        Err(error) => json!({"error": format!("{error:#}")}),
    };
    out
}

/// Whether [`status`] holds no result, edit or running job.
pub fn is_empty(status: &Value) -> bool {
    Operation::ALL.iter().all(|op| status[op.name()].is_null())
        && status["evaluate"].is_null()
        && status["edits"].as_array().is_none_or(Vec::is_empty)
        && status["progress"].is_null()
        && status["knowledge"].is_null()
}

/// One labelled bar per row of `key`, scaled to the largest magnitude.
pub fn bars(rows: &[Value], label: &str, key: &str, width: usize) -> Vec<String> {
    let value = |row: &Value| row[key].as_f64().filter(|v| v.is_finite());
    let max = rows
        .iter()
        .filter_map(value)
        .map(f64::abs)
        .fold(0.0, f64::max);
    rows.iter()
        .map(|row| {
            let name = row[label].to_string();
            match value(row) {
                Some(v) => {
                    let filled = if max > 0.0 {
                        ((v.abs() / max) * width as f64).round() as usize
                    } else {
                        0
                    };
                    let sign = if v < 0.0 { "-" } else { " " };
                    format!(
                        "{name:>4} {sign}{}{} {v:.4}",
                        "█".repeat(filled),
                        "·".repeat(width - filled.min(width))
                    )
                }
                None => format!("{name:>4}  n/a"),
            }
        })
        .collect()
}

/// One checked part of an `analyze` result: its label, verdict and the evidence behind it.
fn checked_part(item: &Value) -> String {
    let part = match item["kind"].as_str() {
        Some("expert") => format!("expert {}", item["expert"]),
        _ => format!("neuron {}", item["neuron"]),
    };
    let label = item["explanation"]
        .as_str()
        .map(|text| format!("{text:?}"))
        .or_else(|| item["category"].as_str().map(|c| format!("{c} text")))
        .unwrap_or_else(|| "unlabelled".into());
    let named = |passed: Option<bool>| -> Vec<&str> {
        item["checks"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, value)| value.as_bool() == passed)
            .map(|(name, _)| name.as_str())
            .collect()
    };
    let verdict = if item["confirmed"].as_bool() == Some(true) {
        "confirmed".to_owned()
    } else {
        let mut reasons = Vec::new();
        let failed = named(Some(false));
        if !failed.is_empty() {
            reasons.push(format!("{} failed", failed.join(", ")));
        }
        let untested = named(None);
        if !untested.is_empty() {
            reasons.push(format!("{} untested: too few texts", untested.join(", ")));
        }
        format!("unconfirmed ({})", reasons.join("; "))
    };
    let causal = &item["causal"];
    let z = causal["z"]
        .as_f64()
        .map_or_else(|| "n/a".to_owned(), |z| format!("{z:.1}"));
    let mut line = format!(
        "  layer {} {part}: {label} · {verdict} · removal moves the output {:.4} nats where it fires vs {:.4} \
         for an equally active part ({} held-out texts, z {z})",
        item["layer"],
        causal["effect"].as_f64().unwrap_or(f64::NAN),
        causal["control_effect"].as_f64().unwrap_or(f64::NAN),
        causal["texts"].as_u64().unwrap_or(0),
    );
    if let Some(score) = item["explanation_score"].as_f64() {
        line += &format!(
            " · explanation {score:.2} vs neutral {:.2}",
            item["control_score"].as_f64().unwrap_or(0.0)
        );
    }
    line
}

/// One `analyze` layer row as text: attention span, the category it serves most, logit-lens
/// agreement, expert specialists and its least-used weight matrix. None when nothing is known.
fn layer_detail(row: &Value) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(kind) = row["attention_type"].as_str() {
        parts.push(format!("{kind} attention"));
    }
    if let Some(category) = row["specialty"].as_str() {
        parts.push(format!("serves {category}"));
    }
    if let Some(agreement) = row["lens"]["agreement"].as_f64() {
        parts.push(format!("lens {:.0}%", agreement * 100.0));
    }
    let specialists: Vec<String> = row["experts"]["specialists"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        .map(|item| {
            format!(
                "e{} {} ×{:.1}",
                item["expert"],
                item["category"].as_str().unwrap_or("?"),
                item["lift"].as_f64().unwrap_or(f64::NAN)
            )
        })
        .collect();
    if !specialists.is_empty() {
        parts.push(format!("experts {}", specialists.join(", ")));
    }
    if let Some(unused) = row["experts"]["unused"].as_u64().filter(|n| *n > 0) {
        parts.push(format!("{unused} experts unused"));
    }
    let writes: Vec<String> = row["writes"]["promotes"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        .filter_map(|item| item["token"].as_str())
        .map(|token| format!("{token:?}"))
        .collect();
    if !writes.is_empty() {
        parts.push(format!("writes {}", writes.join(" ")));
    }
    if let Some(half_life) = row["linear_attention"]["memory"]["median_half_life"].as_f64() {
        parts.push(format!("memory half-life {half_life:.0} tokens"));
    }
    if let Some((name, rank)) = row["structure"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, part)| Some((name, part["effective_rank"].as_f64()?)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
    {
        parts.push(format!("lowest rank {name} {:.0}%", rank * 100.0));
    }
    (!parts.is_empty()).then(|| format!("{:>4} {}", row["layer"].to_string(), parts.join(" · ")))
}

/// Compact terminal summary of one result.
pub fn render(value: &Value) -> String {
    let op = value["op"].as_str().unwrap_or("unknown");
    let model = value["model_id"]
        .as_str()
        .or_else(|| value["model"].as_str())
        .unwrap_or("unknown model");
    let mut out = vec![format!("Weights {op} · {model}")];
    let rows = |key: &str| value[key].as_array().cloned().unwrap_or_default();
    match op {
        "map" => {
            let arch = &value["architecture"];
            let totals = &value["totals"];
            out.push(format!(
                "{} · {} layers · hidden {} · {} heads · {} tensors · {} params · {} bytes",
                arch["model_type"].as_str().unwrap_or("unknown"),
                arch["layers"],
                arch["hidden_size"],
                arch["heads"],
                totals["tensors"],
                totals["params"],
                totals["bytes"]
            ));
            out.push("Parameters per layer:".into());
            out.extend(bars(&rows("layers"), "layer", "params", 24));
        }
        "investigate" => {
            out.push(format!(
                "{} cases · {} / {} single-case forward passes · restoration checked: {}",
                value["case_count"],
                value["forward_passes"],
                value["budget"],
                value["restoration_checked"]
            ));
            out.push("Mean answer-loss change when the layer's residual output is replaced by its input (positive = reference answers less likely):".into());
            out.extend(bars(&rows("layers"), "layer", "delta", 24));
            for layer in rows("layers") {
                if let Some(cases) = layer["cases"].as_array() {
                    for case in cases {
                        out.push(format!(
                            "  layer {} · case {} ({}) · loss delta {}",
                            layer["layer"],
                            case["case"],
                            case["probe"].as_str().unwrap_or("custom"),
                            case["delta"]
                        ));
                    }
                }
            }
            if let Some(limits) = value["limits"].as_str() {
                out.push(limits.into());
            }
            out.push("Use --json for case fingerprints, baseline losses and measured per-case effects; `weights history` retains this run.".into());
        }
        "diagnose_loop" => {
            out.push(format!(
                "{} total tokens ({} prompt + {} generated) · window {} (from {}) · frozen KV cache: {}",
                value["total_tokens"],
                value["prompt_tokens"],
                value["generated_tokens"],
                value["window_tokens"],
                value["window_start"],
                value["used_frozen_kv_cache"]
            ));
            out.push(format!(
                "Target: {} · {} hesitation pivots · {} verbatim repeats · escape token: {}",
                value["target_kind"].as_str().unwrap_or("?"),
                value["hesitation_pivots_found"],
                value["verbatim_repeats_found"],
                value["escape_token"].as_str().unwrap_or("none")
            ));
            if !value["peak_commit_layer"].is_null() || !value["flip_layer"].is_null() {
                out.push(format!(
                    "Logit lens: peak commit layer {} → backtracking flip layer {}",
                    value["peak_commit_layer"], value["flip_layer"]
                ));
            }
            if let Some(pivots) = value["pivots"].as_array()
                && !pivots.is_empty()
            {
                out.push("Pivots (chosen vs escape token):".into());
                for p in pivots.iter().take(8) {
                    out.push(format!(
                        "  #{} pos {} {:?} · P(chosen)={} · P(escape)={} (rank {}) · margin={}",
                        p["pivot"],
                        p["position"],
                        p["phrase"]
                            .as_str()
                            .or_else(|| p["text"].as_str())
                            .unwrap_or("?"),
                        p["prob"],
                        p["escape_prob"],
                        p["escape_rank"],
                        p["margin"]
                    ));
                }
            }
            let attr = &value["attribution"];
            if attr["skipped"].as_bool() == Some(true) {
                out.push("Attribution: skipped (--no-attribute)".into());
            }
            for (label, key, field) in [
                ("Top heads pushing backtrack over escape:", "heads", "head"),
                (
                    "Top neurons pushing backtrack over escape:",
                    "neurons",
                    "neuron",
                ),
                (
                    "Top experts pushing backtrack over escape:",
                    "experts",
                    "expert",
                ),
            ] {
                if let Some(items) = attr[key].as_array()
                    && !items.is_empty()
                {
                    out.push(label.into());
                    for item in items.iter().take(6) {
                        out.push(format!(
                            "  layer {} {field} {} · margin_push={}",
                            item["layer"], item[field], item["margin_push"]
                        ));
                    }
                }
            }
            if let Some(ab) = value["kv_ab"].as_object() {
                out.push("KV precision A/B replay:".into());
                for (name, res) in ab {
                    out.push(format!(
                        "  {name}: {} tokens · closed_thinking={} · hesitation_pivots={}",
                        res["tokens"], res["closed_thinking"], res["hesitation_pivots"]
                    ));
                }
            }
        }
        "stats" => {
            out.push("Weight norm per layer:".into());
            out.extend(bars(&rows("layers"), "layer", "norm", 24));
        }
        "activations" => {
            out.push(format!(
                "{} pairs · hidden {} · suggested layer {}",
                value["pairs"], value["dimension"], value["suggested_layer"]
            ));
            out.push("Contrast score per layer:".into());
            out.extend(bars(&rows("layers"), "layer", "score", 24));
        }
        "trace" if value["mode"] == "heads" => {
            out.push(format!(
                "Layer {} heads · baseline loss {} over {} answer tokens",
                value["layer"], value["baseline_loss"], value["answer_tokens"]
            ));
            out.push("Loss increase when the head is removed:".into());
            out.extend(bars(&rows("heads"), "head", "delta", 24));
        }
        "trace" => {
            out.push(format!(
                "Baseline loss {} over {} answer tokens",
                value["baseline_loss"], value["answer_tokens"]
            ));
            out.push("Loss increase when the layer is skipped:".into());
            out.extend(bars(&rows("layers"), "layer", "delta", 24));
        }
        "generate" => {
            let summary = &value["summary"];
            out.push(format!(
                "{} cases · {} hit the {}-token limit · mean {} tokens · mean repeat ratio {} · {} of {} checked cases passed",
                summary["cases"],
                summary["hit_limit"],
                value["max_tokens"],
                summary["mean_tokens"],
                summary["mean_repeat_ratio"],
                summary["passed"],
                summary["checked"]
            ));
            out.push("Tokens per case:".into());
            out.extend(bars(&rows("cases"), "case", "tokens", 24));
        }
        "direction" => {
            let contrast = if value["negative"].is_null() {
                format!(
                    "{} positive conversations, the span against the rest of each answer",
                    value["positive"]
                )
            } else {
                format!(
                    "{} positive / {} negative conversations",
                    value["positive"], value["negative"]
                )
            };
            let span = if value["span"].is_object() {
                format!(
                    " · last {} tokens before {}",
                    value["span"]["last"],
                    value["span"]["before"].as_str().unwrap_or("answer_end")
                )
            } else {
                String::new()
            };
            out.push(format!(
                "{contrast}{span} · site {} · suggested layers {}",
                value["site"], value["suggested_layers"]
            ));
            out.push("Separation per layer (gap in pooled standard deviations):".into());
            out.extend(bars(&rows("layers"), "layer", "separation", 24));
        }
        "edit" | "combine" => {
            let how = match value["method"].as_str() {
                Some("scale") => "scaled tensors".to_owned(),
                Some("steering") => format!(
                    "steering folded into {} at strength {}",
                    value["steering"]["module"].as_str().unwrap_or("?"),
                    value["steering"]["strength"]
                ),
                Some("combine") => format!(
                    "sum of {} edits",
                    value["sources"].as_array().map_or(0, Vec::len)
                ),
                Some("add") => format!(
                    "direction added at alpha {} of each writer's output size",
                    value["alpha"]
                ),
                _ => format!(
                    "{} columns per layer · alpha {}",
                    value["columns"], value["alpha"]
                ),
            };
            let how = if value["control_seed"].is_u64() {
                format!(
                    "{how} · norm-matched random control (seed {})",
                    value["control_seed"]
                )
            } else {
                how
            };
            out.push(format!(
                "{} · {} · {} parameters edited, {} rewritten ({} of the model){}",
                value["output"].as_str().unwrap_or("?"),
                how,
                value["edited_params"],
                value["rewritten_params"],
                value["fraction_changed"],
                if value["quantized"] == true {
                    " · quantized"
                } else {
                    ""
                }
            ));
            if value["method"] == "scale" {
                out.push("Scaled tensors (edit norm, requantization error relative to it):".into());
                for change in rows("changes") {
                    out.push(format!(
                        "  {} ×{} · rows {} · columns {} · edit norm {} · requantization {}",
                        change["tensor"].as_str().unwrap_or("?"),
                        change["scale"],
                        change["rows"],
                        change["columns"],
                        change["edit_norm"],
                        change["requantization_error"]
                    ));
                }
            } else {
                // project_out and add edit each MLP writer of a layer, so name the writer per row.
                let layers = rows("layers");
                let labelled = |key: &str| {
                    bars(&layers, "layer", key, 24)
                        .into_iter()
                        .zip(&layers)
                        .map(|(line, row)| match row["writer"].as_str() {
                            Some(writer) => format!("{line} · {writer}"),
                            None => line,
                        })
                        .collect::<Vec<_>>()
                };
                out.push("Edit norm per layer:".into());
                out.extend(labelled("edit_norm"));
                if value["quantized"] == true {
                    out.push("Requantization error per layer:".into());
                    out.extend(labelled("requantization_error"));
                }
            }
        }
        "analyze" => {
            let summary = &value["summary"];
            let findings = rows("findings");
            if !findings.is_empty() {
                out.push("What the analysis found:".into());
                for line in &findings {
                    out.push(format!("  - {}", line.as_str().unwrap_or("")));
                }
            }
            out.push(format!(
                "{} layers · {} probe texts · baseline loss {} · most important layers {} · least important {}",
                value["layer_count"],
                value["probes"],
                value["baseline_loss"],
                summary["most_important_layers"],
                summary["least_important_layers"]
            ));
            out.push(format!("Heads by role: {}", summary["heads_by_role"]));
            for head in summary["induction_heads"]
                .as_array()
                .into_iter()
                .flatten()
                .take(5)
            {
                out.push(format!(
                    "  induction head: layer {} head {} · copy attention {:.2}",
                    head["layer"],
                    head["head"],
                    head["induction"].as_f64().unwrap_or(f64::NAN)
                ));
            }
            if let Some(forms) = summary["answer_forms_at"].as_object() {
                let parts: Vec<String> = forms
                    .iter()
                    .map(|(category, layer)| format!("{category} {layer}"))
                    .collect();
                out.push(format!(
                    "Prediction settles at layer: {}",
                    parts.join(" · ")
                ));
            }
            out.push("Loss increase when the layer is skipped:".into());
            out.extend(bars(&rows("layers"), "layer", "importance", 24));
            let details: Vec<String> = rows("layers").iter().filter_map(layer_detail).collect();
            if !details.is_empty() {
                out.push("Per layer:".into());
                out.extend(details);
            }
            let checked = summary["checked_parts"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if !checked.is_empty() {
                out.push(
                    "Checked parts (confirmed = every check that applies passed: removing the part where it \
                     fires changes the output more than removing an equally active part, on held-out text; \
                     its category holds on both halves of the text; and its explanation ranks held-out \
                     snippets better than a neutral description):"
                        .into(),
                );
                for item in checked.iter().take(12) {
                    out.push(checked_part(item));
                }
            }
            match value["explainer"].as_str() {
                Some("self") => out.push("Explanations written and rated by the analyzed model itself.".into()),
                Some(explainer) => out.push(format!(
                    "Explanations written and rated by {explainer}; the analyzed model did every measurement."
                )),
                None => {}
            }
            for note in value["notes"].as_array().into_iter().flatten() {
                out.push(format!("Note: {}", note.as_str().unwrap_or("")));
            }
        }
        "attribute" => {
            let key = value["ranked_by"].as_str().unwrap_or("support");
            out.push(format!(
                "{} cases · {} wanted · {} neutral · focus {} · ranked by {key} (estimated loss rise if removed)",
                value["cases"],
                value["wanted"],
                value["neutral"],
                value["focus"].as_str().unwrap_or("answer")
            ));
            for (title, list, field) in [
                ("Attention heads", "heads", "head"),
                ("MLP neurons", "neurons", "neuron"),
            ] {
                out.push(format!("{title}:"));
                for row in rows(list).iter().take(10) {
                    let mut line = format!(
                        "  layer {} {field} {} · {key} {:.4} · agreement {:.2}",
                        row["layer"],
                        row[field],
                        row[key].as_f64().unwrap_or(f64::NAN),
                        row["agreement"].as_f64().unwrap_or(f64::NAN)
                    );
                    if let Some(induction) = row["induction"].as_f64() {
                        line.push_str(&format!(" · induction attention {induction:.2}"));
                    }
                    for (label, tokens) in [("promotes", "promotes"), ("suppresses", "suppresses")]
                    {
                        if let Some(words) = row[tokens].as_array() {
                            let words: Vec<String> = words
                                .iter()
                                .map(|w| format!("{:?}", w.as_str().unwrap_or("")))
                                .collect();
                            line.push_str(&format!(" · {label} {}", words.join(" ")));
                        }
                    }
                    out.push(line);
                }
            }
            for note in value["notes"].as_array().into_iter().flatten() {
                out.push(format!("Note: {}", note.as_str().unwrap_or("")));
            }
            out.push("Per layer:".into());
            out.extend(bars(&rows("layers"), "layer", key, 24));
        }
        "try" => {
            out.push(format!(
                "{} · {} answer tokens · baseline loss {} · {} neutral cases",
                value["method"].as_str().unwrap_or("?"),
                value["answer_tokens"],
                value["baseline_loss"],
                value["neutral_cases"]
            ));
            out.push("Per dose (loss change on the cases, drift from the intact model on neutral answers):".into());
            for dose in rows("doses") {
                out.push(format!(
                    "  dose {} · loss {:+} · neutral drift {} · requantization {}{}",
                    dose["dose"],
                    dose["delta"].as_f64().unwrap_or(f64::NAN),
                    dose["neutral_kl"],
                    dose["max_requantization_error"],
                    if dose["noisy"] == true {
                        " · noisy"
                    } else {
                        ""
                    }
                ));
            }
        }
        "evaluate" => {
            out.push(format!(
                "Edit {}: {} · {} wins, {} losses, {} ties over {} held-out cases · p {}",
                value["edit"].as_str().unwrap_or("?"),
                if value["passed"] == true {
                    "passed"
                } else {
                    "not passed"
                },
                value["wins"],
                value["losses"],
                value["ties"],
                value["cases"],
                value["p_value"]
            ));
            for (label, key) in [("base", "base"), ("edit", "edited")] {
                let summary = &value[key];
                out.push(format!(
                    "{label:>4}: {} token-limit hits · mean {} tokens · mean repeat ratio {} · {} of {} checked cases passed",
                    summary["hit_limit"],
                    summary["mean_tokens"],
                    summary["mean_repeat_ratio"],
                    summary["passed"],
                    summary["checked"]
                ));
            }
            let interval = |value: &Value| {
                format!(
                    "{:+.1} (95% CI {:+.1} to {:+.1})",
                    value["mean"].as_f64().unwrap_or(f64::NAN),
                    value["low"].as_f64().unwrap_or(f64::NAN),
                    value["high"].as_f64().unwrap_or(f64::NAN)
                )
            };
            for (label, key) in [("answer", "tokens"), ("thinking", "thinking_tokens")] {
                let change = &value["lengths"][key];
                if change.is_object() {
                    let against = &value["control"]["lengths"][key];
                    out.push(format!(
                        "Mean {label} tokens, edit − base: {}{}",
                        interval(change),
                        if against.is_object() {
                            format!(" · edit − control: {}", interval(against))
                        } else {
                            String::new()
                        }
                    ));
                }
            }
            let control = &value["control"];
            if control.is_object() {
                out.push(format!(
                    "Against a norm-matched random edit: {} wins, {} losses, {} ties · {}",
                    control["wins"],
                    control["losses"],
                    control["ties"],
                    if control["beaten"] == true {
                        "the direction did better"
                    } else {
                        "the direction did no better"
                    }
                ));
            } else if let Some(reason) = value["control_unavailable"].as_str() {
                out.push(format!("No random control: {reason}"));
            }
            let quality = &value["quality"];
            if let Some(change) = quality["relative_change"].as_f64() {
                out.push(format!(
                    "General probe-text loss: base {} → edit {} ({:+.1}%)",
                    quality["base_probe_loss"],
                    quality["edited_probe_loss"],
                    change * 100.0
                ));
            }
            let rows = rows("rows");
            if !rows.is_empty() {
                out.push("Case  outcome  base tokens/limit  edit tokens/limit".into());
                for row in rows {
                    let side = |side: &Value| {
                        format!(
                            "{}{}{}",
                            side["tokens"],
                            if side["hit_limit"] == true {
                                " limit"
                            } else {
                                ""
                            },
                            if side["passed"] == false {
                                " failed"
                            } else {
                                ""
                            }
                        )
                    };
                    out.push(format!(
                        "{:>4}  {:<7}  {:<17}  {}",
                        row["case"],
                        row["outcome"].as_str().unwrap_or("?"),
                        side(&row["base"]),
                        side(&row["edited"])
                    ));
                }
            }
            if let Some(reason) = value["reason"].as_str() {
                out.push(format!("Not admitted: {reason}"));
            }
        }
        "compare" => {
            out[0] = format!(
                "Weights compare · {} → {}",
                value["before"].as_str().unwrap_or("?"),
                value["after"].as_str().unwrap_or("?")
            );
            out.push(format!(
                "Baseline loss {} → {} · heads by role {} → {}",
                value["baseline_loss"]["before"],
                value["baseline_loss"]["after"],
                value["heads_by_role"]["before"],
                value["heads_by_role"]["after"]
            ));
            out.push("Importance change per layer:".into());
            out.extend(bars(&rows("layers"), "layer", "importance", 24));
        }
        "experiment" => out.push(format!(
            "Experiment {}: {} of {} model runs used · {} prompts seen over {} runs",
            value["experiment"].as_str().unwrap_or("?"),
            value["used"],
            value["budget"],
            value["prompts"],
            value["runs"]
        )),
        _ => out.push(value.to_string()),
    }
    let experiment = &value["experiment"];
    if experiment.is_object() && op != "evaluate" {
        out.push(format!(
            "Experiment {}: {} of {} model runs used",
            experiment["name"].as_str().unwrap_or("?"),
            experiment["used"],
            experiment["budget"]
        ));
    }
    out.join("\n")
}

/// One line of what an edit changed, for the edited-copies list.
fn describe(details: &Value) -> String {
    let noise = details["max_requantization_error"]
        .as_f64()
        .filter(|noise| *noise > 0.0)
        .map_or_else(String::new, |noise| format!(" · requantization {noise:.2}"));
    match details["method"].as_str() {
        Some("scale") => format!(
            " · scaled {} · {} params{noise}",
            details["tensors"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| format!("{} ×{}", t["tensor"].as_str().unwrap_or("?"), t["scale"]))
                .collect::<Vec<_>>()
                .join(", "),
            details["edited_params"]
        ),
        Some("steering") => format!(
            " · steering into {} at strength {} · {} params{noise}",
            details["module"].as_str().unwrap_or("?"),
            details["strength"],
            details["edited_params"]
        ),
        Some("combine") => format!(
            " · sum of {} · {} params{noise}",
            details["sources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" + "),
            details["edited_params"]
        ),
        Some("add") => format!(
            " · add along direction layers {} · alpha {} · {} params{noise}",
            details["layers"], details["alpha"], details["edited_params"]
        ),
        Some(_) => format!(
            " · project_out layers {} · {} columns · alpha {} · {} params{noise}",
            details["layers"], details["columns"], details["alpha"], details["edited_params"]
        ),
        None => String::new(),
    }
}

/// Terminal list of kept runs ([`history`]): id, operation, experiment and the result's summary.
pub fn render_history(rows: &Value) -> String {
    let rows = rows.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return "No kept weights runs yet.".into();
    }
    rows.iter()
        .map(|row| {
            let experiment = row["experiment"]
                .as_str()
                .map_or_else(String::new, |name| format!(" · experiment {name}"));
            format!(
                "{} · {}{experiment} · {}",
                row["id"].as_str().unwrap_or("?"),
                row["op"].as_str().unwrap_or("?"),
                row["summary"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Terminal summary of [`status`]: the target, any running job, every stored result and the
/// edited copies.
pub fn render_status(status: &Value) -> String {
    let target = &status["target"];
    let mut out = vec![match target["path"].as_str() {
        Some(path) => format!("Model: {path}"),
        None => format!(
            "Unsupported model: {}",
            target["unsupported"].as_str().unwrap_or("unknown")
        ),
    }];
    let progress = &status["progress"];
    if !progress.is_null() {
        let counts = match (progress["completed"].as_u64(), progress["total"].as_u64()) {
            (Some(done), Some(total)) => format!(" {done}/{total}"),
            _ => String::new(),
        };
        out.push(format!(
            "Running: {}{counts}",
            progress["phase"].as_str().unwrap_or("working")
        ));
    }
    let results = Operation::ALL
        .iter()
        .map(|op| &status[op.name()])
        .chain([&status["evaluate"]]);
    for result in results.filter(|result| !result.is_null()) {
        out.push(String::new());
        out.push(render(result));
    }
    if !status["knowledge"].is_null() {
        out.push(knowledge::render(&status["knowledge"]));
    }
    let edits = status["edits"].as_array().cloned().unwrap_or_default();
    if !edits.is_empty() {
        out.push(String::new());
        out.push("Edited copies:".into());
        for edit in edits {
            let state = match edit["passed"].as_bool() {
                Some(true) => "evaluation passed",
                Some(false) => "evaluation not passed",
                None => "not evaluated",
            };
            out.push(format!(
                "  {} · experiment {} · {state}{}",
                edit["name"].as_str().unwrap_or("?"),
                edit["experiment"].as_str().unwrap_or("?"),
                describe(&edit["details"])
            ));
        }
    }
    if is_empty(status) {
        out.push("No results yet. Run `dial weights map` or `/weights map` first.".into());
    }
    out.join("\n")
}

/// The instruction a model turn receives for `/weights improve GOAL`: the user's goal in their own
/// words plus the stages of the `model_weights` loop. It grants nothing; every operation still
/// needs approval and only the user can promote an edit.
pub fn improvement_prompt(goal: &str) -> String {
    include_str!("weights/playbook.md").replace("{goal}", &expand_goal(goal))
}

pub mod dashboard;
mod edits;
pub mod explainer;
mod guide;
mod history;
pub mod knowledge;
pub mod tool;

#[cfg(test)]
mod tests;
