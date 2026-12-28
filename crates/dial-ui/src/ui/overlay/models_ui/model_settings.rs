//! A profile editor for the explicitly targeted model; browsing never changes the active model.
//!
//! Values are grouped into sections. Toggles and choices cycle with Left/Right, numbers step the same
//! way (Enter types an exact value), text rows take plain typed text, and anything else is a TOML
//! literal. Local models add rows read from their own files: each option the chat template accepts,
//! and the installed draft models that can speed up an MLX model. Every change is validated against
//! the provider capabilities and saved immediately; unset values inherit Dial or provider defaults.
use super::{
    DrawCtx, OverlayEvent,
    widgets::{
        ALREADY_DEFAULT, FormAction, FormInput, SettingColumns, editor_spans, field_detail, fit,
        form_footer, form_status, panel, scope_name, section_rows, section_rule, setting_value,
    },
};
use crate::{
    config::settings_store::Scope,
    llm::{
        local_evidence::{self, Current, Suggestion},
        local_server,
        profiles::{ModelProfile, ReasoningApi},
        template_options::{self, OptionKind, TemplateOption},
    },
    ui::{
        chrome::{self, Section},
        editor::Editor,
        keys::Keymap,
        text,
        theme::{Sym, Tok},
    },
};
use crossterm::event::{Event, KeyCode};
use ratatui::{
    Frame,
    style::Modifier,
    text::{Line, Span},
};
use std::{borrow::Cow, path::Path};

#[derive(Clone)]
enum Kind {
    Number {
        min: f64,
        max: f64,
        step: f64,
        start: f64,
        int: bool,
    },
    /// Fixed options; `bare` options are numbers and are saved without quotes.
    Choice {
        options: &'static [&'static str],
        optional: bool,
        bare: bool,
    },
    /// Options found at runtime (template literals, installed draft models); always optional text.
    Found(Vec<String>),
    Toggle,
    /// Always on or off; there is no default to follow.
    Switch,
    /// Plain text: typed without quotes and saved as a string.
    Text,
    /// Text that may span lines, saved exactly as given.
    Block,
    /// Names typed with commas between them and saved as an array.
    List,
    Toml,
}

#[derive(Clone)]
struct Field {
    path: Cow<'static, str>,
    label: Cow<'static, str>,
    section: &'static str,
    kind: Kind,
    help: Cow<'static, str>,
}

const fn field(
    path: &'static str,
    label: &'static str,
    section: &'static str,
    kind: Kind,
    help: &'static str,
) -> Field {
    Field {
        path: Cow::Borrowed(path),
        label: Cow::Borrowed(label),
        section,
        kind,
        help: Cow::Borrowed(help),
    }
}

const fn choice(options: &'static [&'static str], optional: bool) -> Kind {
    Kind::Choice {
        options,
        optional,
        bare: false,
    }
}

const EFFORTS: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

const fn float(min: f64, max: f64, step: f64, start: f64) -> Kind {
    Kind::Number {
        min,
        max,
        step,
        start,
        int: false,
    }
}
const fn int(min: f64, max: f64, step: f64, start: f64) -> Kind {
    Kind::Number {
        min,
        max,
        step,
        start,
        int: true,
    }
}

/// The `chat_template_kwargs` table every template row writes into.
const TEMPLATE_KWARGS: &str = "local_sampling.chat_template_kwargs";
const DRAFT_MODEL: &str = "local_runtime.draft_model";
/// On/off row for the optional `gemini_cache` table.
const GEMINI_CACHE: &str = "gemini_cache";

static FIELDS: &[Field] = &[
    field(
        "context_window",
        "Context size",
        "Context",
        int(
            2048.0,
            2_097_152.0,
            1024.0,
            crate::llm::model_config::DEFAULT_CONTEXT_WINDOW as f64,
        ),
        "This model's history/compaction cap, limited by model/server capacity. Reset follows shared defaults. Local and cloud context defaults apply to future model selections; this does not resize an external server.",
    ),
    field(
        "temperature",
        "Temperature",
        "SAMPLING",
        float(0.0, 2.0, 0.05, 0.2),
        "Randomness of the output. Lower is more deterministic and usually better for coding.",
    ),
    field(
        "top_p",
        "Top-p",
        "SAMPLING",
        float(0.0, 1.0, 0.05, 0.95),
        "Nucleus sampling: only the most likely tokens whose probabilities add up to this value are considered.",
    ),
    field(
        "max_tokens",
        "Max output tokens",
        "Output",
        int(1.0, 1_048_576.0, 1024.0, 8192.0),
        "Upper bound on tokens generated per model response, including reasoning where the provider counts it.",
    ),
    field(
        "reasoning_effort",
        "Reasoning effort",
        "Reasoning",
        choice(EFFORTS, true),
        "How much the model thinks before answering. Higher costs more time and tokens.",
    ),
    field(
        "thinking",
        "Thinking",
        "Reasoning",
        Kind::Toggle,
        "Force extended thinking on or off. Default lets the provider and reasoning effort decide.",
    ),
    field(
        "thinking_budget",
        "Thinking budget",
        "Reasoning",
        int(1024.0, 1_048_576.0, 1024.0, 4096.0),
        "Token budget for Anthropic-style extended thinking. Must stay below the output limit.",
    ),
    field(
        "prompt_cache",
        "Prompt caching",
        "Caching",
        Kind::Toggle,
        "Reuse the stable prompt prefix between requests to cut cost and latency. Default is automatic.",
    ),
    field(
        "cache_retention",
        "Cache lifetime",
        "Caching",
        choice(&["auto", "short", "long"], false),
        "How long cached prompt prefixes live. Auto uses 1 hour for subscription sign-in and 5 minutes otherwise.",
    ),
    field(
        "system_instructions",
        "Added instructions",
        "Instructions",
        Kind::Block,
        "Extra system instructions sent only to this model, after Dial's own prompt and your project's instructions.",
    ),
    field(
        "edit_mode",
        "Edit style",
        "Agent behavior",
        choice(&["hashline", "replace", "apply_patch", "patch"], true),
        "Choose the grammar shown to this model for the edit tool. Unset inherits the preferred style (default: hashline). Other supported grammars still work.",
    ),
    field(
        "tools",
        "Tool allow-list",
        "Agent behavior",
        Kind::List,
        "Limit which tools this model sees, e.g. read, grep, edit. Blank offers the normal set.",
    ),
    field(
        "tool_dialect",
        "Tool call format",
        "Local tools",
        choice(crate::llm::tool_dialect::ToolDialect::NAMES, true),
        "Unset uses the server's native tool calls. When the server returns tool calls as plain text, choose the format whose call syntax the model emits; the list shows every format Dial reads. Text calls follow recovered-call approval rules.",
    ),
    field(
        "local_sampling.top_k",
        "Top-k",
        "Local sampling",
        int(0.0, 1000.0, 5.0, 40.0),
        "Only sample from the k most likely tokens. 0 disables the limit.",
    ),
    field(
        "local_sampling.min_p",
        "Min-p",
        "Local sampling",
        float(0.0, 1.0, 0.01, 0.05),
        "Drop tokens less likely than this fraction of the best token. A good alternative to top-p.",
    ),
    field(
        "local_sampling.seed",
        "Seed",
        "Local sampling",
        int(0.0, 4_294_967_295.0, 1.0, 0.0),
        "Fixed random seed for repeatable output. Needs the seed capability to be declared.",
    ),
    field(
        "local_sampling.stop",
        "Stop strings",
        "Local sampling",
        Kind::List,
        "End the reply as soon as the model writes one of these. Up to 16, separated by commas.",
    ),
    field(
        "local_sampling.xtc_probability",
        "XTC probability",
        "Local sampling",
        float(0.0, 1.0, 0.05, 0.1),
        "Chance of excluding top choices to increase variety. 0 turns XTC off.",
    ),
    field(
        "local_sampling.xtc_threshold",
        "XTC threshold",
        "Local sampling",
        float(0.0, 1.0, 0.05, 0.1),
        "Probability above which a token may be excluded by XTC.",
    ),
    field(
        "local_sampling.repetition_penalty",
        "Repetition penalty",
        "Repetition",
        float(0.0, 3.0, 0.05, 1.1),
        "Discourage repeating recent tokens. 1.0 is neutral; slightly above 1 reduces loops.",
    ),
    field(
        "local_sampling.repetition_context_size",
        "Repetition window",
        "Repetition",
        int(0.0, 8192.0, 16.0, 64.0),
        "How many recent tokens the repetition penalty looks back over.",
    ),
    field(
        "local_sampling.presence_penalty",
        "Presence penalty",
        "Repetition",
        float(-2.0, 2.0, 0.1, 0.0),
        "Penalize any token that already appeared, encouraging new topics.",
    ),
    field(
        "local_sampling.presence_context_size",
        "Presence window",
        "Repetition",
        int(0.0, 8192.0, 16.0, 64.0),
        "How many recent tokens the presence penalty considers.",
    ),
    field(
        "local_sampling.frequency_penalty",
        "Frequency penalty",
        "Repetition",
        float(-2.0, 2.0, 0.1, 0.0),
        "Penalize tokens in proportion to how often they appeared.",
    ),
    field(
        "local_sampling.frequency_context_size",
        "Frequency window",
        "Repetition",
        int(0.0, 8192.0, 16.0, 64.0),
        "How many recent tokens the frequency penalty considers.",
    ),
    field(
        TEMPLATE_KWARGS,
        "All template arguments",
        "Chat template",
        Kind::Toml,
        "Every chat template argument as one TOML table, e.g. { enable_thinking = false }. Options this model's template reads are listed above it on their own rows.",
    ),
    field(
        DRAFT_MODEL,
        "Draft model",
        "Local runtime",
        Kind::Text,
        "A smaller model with the same tokenizer that drafts tokens for speculative decoding. Type a model id or path. Any value on this page replaces the global local_runtime for this model; Dial restarts its MLX server to apply it.",
    ),
    field(
        "local_runtime.num_draft_tokens",
        "Draft tokens",
        "Local runtime",
        int(1.0, 16.0, 1.0, 3.0),
        "Tokens the draft model proposes per step. Needs a draft model; default 3.",
    ),
    field(
        "local_runtime.kv_bits",
        "KV cache bits",
        "Local runtime",
        Kind::Choice {
            options: &["2", "3", "4", "6", "8"],
            optional: true,
            bare: true,
        },
        "Quantize the KV cache to this many bits: less memory for long contexts, slightly lower quality. Default keeps it unquantized.",
    ),
    field(
        "local_runtime.kv_group_size",
        "KV group size",
        "Local runtime",
        Kind::Choice {
            options: &["32", "64", "128"],
            optional: true,
            bare: true,
        },
        "Quantization group size for the KV cache. Needs KV cache bits.",
    ),
    field(
        "local_runtime.quantized_kv_start",
        "Quantize KV after",
        "Local runtime",
        int(0.0, 1_048_576.0, 1024.0, 4096.0),
        "Keep the first this-many tokens of the KV cache at full precision. Needs KV cache bits.",
    ),
    field(
        "keep_alive",
        "Keep loaded",
        "Ollama",
        choice(&["5m", "30m", "1h", "4h", "-1"], true),
        "How long Ollama keeps the model in memory after a request; -1 keeps it loaded. Default is Ollama's own.",
    ),
    field(
        "openrouter_routing.sort",
        "Prefer providers by",
        "OpenRouter",
        choice(&["price", "latency", "throughput"], true),
        "What OpenRouter should put first when it picks a provider. Default balances them.",
    ),
    field(
        "openrouter_routing.order",
        "Try providers in order",
        "OpenRouter",
        Kind::List,
        "Provider names to try first, in this order, e.g. anthropic, amazon-bedrock.",
    ),
    field(
        "openrouter_routing.only",
        "Only use providers",
        "OpenRouter",
        Kind::List,
        "Never route to a provider outside this list.",
    ),
    field(
        "openrouter_routing.ignore",
        "Never use providers",
        "OpenRouter",
        Kind::List,
        "Providers OpenRouter must skip.",
    ),
    field(
        "openrouter_routing.allow_fallbacks",
        "Allow fallback providers",
        "OpenRouter",
        Kind::Toggle,
        "Off fails the request instead of moving to another provider.",
    ),
    field(
        "openrouter_routing.require_parameters",
        "Require full support",
        "OpenRouter",
        Kind::Toggle,
        "On uses only providers that support every parameter in the request.",
    ),
    field(
        "openrouter_routing.data_collection",
        "Data collection",
        "OpenRouter",
        choice(&["allow", "deny"], true),
        "Deny skips providers that may store or train on your data.",
    ),
    field(
        "openrouter_routing.zdr",
        "Zero data retention",
        "OpenRouter",
        Kind::Toggle,
        "On uses only endpoints with a zero data retention policy.",
    ),
    field(
        "openrouter_routing.max_price.prompt",
        "Max input price",
        "OpenRouter",
        float(0.0, 1000.0, 0.5, 5.0),
        "Highest price to pay, in USD per million input tokens.",
    ),
    field(
        "openrouter_routing.max_price.completion",
        "Max output price",
        "OpenRouter",
        float(0.0, 1000.0, 0.5, 15.0),
        "Highest price to pay, in USD per million output tokens.",
    ),
    field(
        "openrouter_routing.max_price.request",
        "Max price per request",
        "OpenRouter",
        float(0.0, 100.0, 0.01, 0.05),
        "Highest fixed fee to pay per request, in USD.",
    ),
    field(
        "openrouter_routing.max_price.image",
        "Max price per image",
        "OpenRouter",
        float(0.0, 100.0, 0.01, 0.05),
        "Highest price to pay per image, in USD.",
    ),
    field(
        GEMINI_CACHE,
        "Explicit caching",
        "Gemini caching",
        Kind::Switch,
        "Store long prompts with Google for reuse. Google bills for the storage; ordinary automatic caching works without this.",
    ),
    field(
        "gemini_cache.ttl_secs",
        "Keep cache for (seconds)",
        "Gemini caching",
        int(30.0, 3600.0, 30.0, 300.0),
        "How long Google stores, and bills for, each cached prompt.",
    ),
    field(
        "gemini_cache.min_tokens",
        "Smallest prompt to cache",
        "Gemini caching",
        int(2048.0, 1_048_576.0, 1024.0, 4096.0),
        "Prompts shorter than this many tokens are not cached.",
    ),
    field(
        "gemini_cache.max_entries",
        "Cached prompts at once",
        "Gemini caching",
        int(1.0, 32.0, 1.0, 4.0),
        "The most cached prompts to keep.",
    ),
    field(
        "gemini_cache.max_prefix_bytes",
        "Largest cached prompt (bytes)",
        "Gemini caching",
        int(1024.0, 4_194_304.0, 65_536.0, 1_048_576.0),
        "Prompts larger than this are not cached.",
    ),
    field(
        "capabilities.temperature",
        "Accepts temperature",
        "Model support",
        Kind::Switch,
        "Turn on only if this model's API accepts a temperature.",
    ),
    field(
        "capabilities.top_p",
        "Accepts top-p",
        "Model support",
        Kind::Switch,
        "Turn on only if this model's API accepts top-p.",
    ),
    field(
        "capabilities.seed",
        "Accepts a seed",
        "Model support",
        Kind::Switch,
        "Turn on only if this model's API accepts a seed.",
    ),
    field(
        "capabilities.tools",
        "Can call tools",
        "Model support",
        Kind::Toggle,
        "Off stops Dial from offering tools to this model.",
    ),
    field(
        "capabilities.parallel_tool_calls",
        "Parallel tool calls",
        "Model support",
        Kind::Toggle,
        "Whether the model may call several tools in one reply.",
    ),
    field(
        "capabilities.strict_tools",
        "Strict tool arguments",
        "Model support",
        Kind::Switch,
        "Ask the API to enforce tool argument schemas. Only for endpoints that support it.",
    ),
    field(
        "capabilities.vision",
        "Reads images",
        "Model support",
        Kind::Toggle,
        "Default uses what Dial knows about this model.",
    ),
    field(
        "capabilities.audio",
        "Reads audio",
        "Model support",
        Kind::Toggle,
        "Default uses what Dial knows about this model.",
    ),
    field(
        "capabilities.video",
        "Reads video",
        "Model support",
        Kind::Toggle,
        "Default uses what Dial knows about this model.",
    ),
    field(
        "capabilities.reasoning",
        "Thinking controls",
        "Model support",
        choice(
            &[
                "none",
                "openai-effort",
                "openai-responses",
                "anthropic-budget",
                "anthropic-adaptive",
                "gemini-budget",
                "gemini-level",
                "ollama-think",
            ],
            false,
        ),
        "How this model's API controls thinking. Changing it clears this model's thinking settings.",
    ),
    field(
        "capabilities.reasoning_efforts",
        "Effort levels it accepts",
        "Model support",
        Kind::List,
        "Only the levels this exact model documents.",
    ),
    field(
        "capabilities.prompt_cache",
        "Supports prompt caching",
        "Model support",
        Kind::Switch,
        "Turn on only if this endpoint documents prompt cache controls.",
    ),
    field(
        "capabilities.output_limit",
        "Output limit field",
        "Model support",
        choice(&["max-tokens", "max-completion-tokens"], false),
        "The request field this endpoint reads the output limit from.",
    ),
    field(
        "capabilities",
        "Declared capabilities",
        "Advanced",
        Kind::Toml,
        "What this exact model supports, one line per capability. Settings are validated against it. Opens the exact values as TOML.",
    ),
];

fn shown(field: &Field, profile: &ModelProfile, gguf: bool) -> bool {
    let mlx = profile.provider == "mlx";
    // llama.cpp has one penalty window and no KV group size or delayed quantization.
    if gguf
        && matches!(
            field.path.as_ref(),
            "local_sampling.presence_context_size"
                | "local_sampling.frequency_context_size"
                | "local_runtime.kv_group_size"
                | "local_runtime.quantized_kv_start"
        )
    {
        return false;
    }
    let provider = profile.provider.as_str();
    let local = is_local_provider(provider);
    match field.path.as_ref() {
        "capabilities.seed" => return local,
        "capabilities.prompt_cache" => {
            return !local && !matches!(provider, "anthropic" | "gemini" | "chatgpt");
        }
        "capabilities.output_limit" => {
            return !matches!(provider, "anthropic" | "gemini" | "ollama" | "chatgpt");
        }
        _ => {}
    }
    match field.section {
        "Local tools" => profile.supports_tool_dialect(),
        "Local sampling" | "Repetition" => {
            let field = field.path.strip_prefix("local_sampling.");
            mlx || match profile.provider.as_str() {
                "lm-studio" => {
                    field.is_some_and(crate::llm::local_sampling::LocalSampling::lmstudio_field)
                }
                "ollama" => {
                    field.is_some_and(crate::llm::local_sampling::LocalSampling::ollama_field)
                }
                _ => false,
            }
        }
        "Chat template" | "Local runtime" => mlx,
        "Ollama" => profile.provider == "ollama",
        "OpenRouter" => profile.provider == "openrouter",
        "Gemini caching" => profile.provider == "gemini",
        // These protocols reject explicit cache controls at request time.
        "Caching" => !matches!(
            profile.provider.as_str(),
            "mlx" | "lm-studio" | "ollama" | "gemini"
        ),
        "Reasoning" => !mlx || profile.capabilities.reasoning != ReasoningApi::None,
        _ => true,
    }
}

/// One row for an option the model's chat template reads, saved under `chat_template_kwargs`.
fn template_row(option: TemplateOption) -> Field {
    let (kind, what) = match option.kind {
        OptionKind::Flag => (Kind::Toggle, "an on/off switch"),
        OptionKind::Choice(options) => (Kind::Found(options), "one of the values it compares"),
        OptionKind::Text => (Kind::Text, "a value; type it"),
    };
    let default = option.default.map_or_else(
        || "Default lets the template decide.".to_owned(),
        |value| format!("The template's own default is {value}."),
    );
    Field {
        path: Cow::Owned(format!("{TEMPLATE_KWARGS}.{}", option.name)),
        label: Cow::Owned(option.name.clone()),
        section: "Chat template",
        kind,
        help: Cow::Owned(format!(
            "This model's chat template reads `{}` as {what}. {default} Sent as chat_template_kwargs.{} with every request.",
            option.name, option.name
        )),
    }
}

/// One row of the page as data, for frontends that draw their own editor.
pub struct SettingsRow {
    pub path: String,
    pub label: String,
    pub section: &'static str,
    pub help: String,
    /// `number`, `choice`, `toggle` (on, off or default), `switch` (on or off), `text`,
    /// `block` (text that may span lines, kept exactly), `list`
    /// (comma-separated names) or `arguments` (adds a named value under `path`).
    pub kind: &'static str,
    /// The choices that can be saved now; for `text` and `list` they are only suggestions.
    pub options: Vec<String>,
    /// Whether the row can follow a default instead of holding a value.
    pub optional: bool,
    pub range: Option<NumberRange>,
    /// The override as `edit` accepts it; `None` follows the default.
    pub value: Option<String>,
    pub unsupported: Option<&'static str>,
    /// The row to change first, when `unsupported` only waits for another setting.
    pub needs: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub struct NumberRange {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub int: bool,
}

pub struct ModelSettingsOverlay {
    pub name: String,
    profile: ModelProfile,
    /// Served by llama.cpp rather than the MLX server.
    gguf: bool,
    /// Served by MLX-VLM, which reads fewer request controls than MLX-LM.
    vlm: bool,
    /// Resolved by the application without this profile's edit pin; never saved into the profile.
    inherited_edit_mode: Option<String>,
    fields: Vec<Field>,
    cursor: usize,
    scroll: usize,
    /// Page-key step from the most recently drawn list height.
    page: usize,
    scope: Scope,
    project_name: String,
    /// Main-model tuning may activate its profile; selected-model tuning must not switch main.
    activate_profile: bool,
    editor: Option<Editor>,
    pending: Option<(ModelProfile, String)>,
    message: Option<(String, bool)>,
    /// Evidence-backed setting suggestions for a local model (see `with_suggestions`); applied by Enter.
    suggestions: Vec<Suggestion>,
    /// The suggestion whose save is in flight; removed from the list once the save succeeds.
    staged_suggestion: Option<usize>,
}

impl ModelSettingsOverlay {
    pub fn new(name: String, profile: ModelProfile) -> Self {
        let gguf = profile.provider == "mlx"
            && crate::llm::local_format::serves_with_llama_cpp(&profile.model);
        let vlm = profile.provider == "mlx"
            && !gguf
            && crate::llm::catalog::uses_mlx_vlm(Path::new(&profile.model));
        let fields = FIELDS
            .iter()
            .filter(|f| shown(f, &profile, gguf))
            .cloned()
            .collect();
        Self {
            name,
            profile,
            gguf,
            vlm,
            inherited_edit_mode: None,
            fields,
            cursor: 0,
            scroll: 0,
            page: 6,
            scope: Scope::Project,
            project_name: "this project".into(),
            activate_profile: true,
            editor: None,
            pending: None,
            message: None,
            suggestions: Vec::new(),
            staged_suggestion: None,
        }
    }

    /// Edit a selected model without changing the main model or its explicit profile pin.
    pub fn for_selected_model(mut self) -> Self {
        self.activate_profile = false;
        self
    }

    /// Whether the controller should also pin this profile as the main model's profile.
    pub fn activates_profile(&self) -> bool {
        self.activate_profile
    }

    /// Use the same visible storage destination as the enclosing model picker.
    pub fn with_scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self
    }

    pub fn with_project_name(mut self, name: &str) -> Self {
        self.project_name = text::one_line(name);
        self
    }
    /// Supplies Dial's effective grammar with this profile's pin cleared. Kept separately so resetting
    /// or cycling back to inheritance never persists the resolved fallback as a model pin.
    pub fn with_inherited_edit_mode(mut self, mode: String) -> Self {
        self.inherited_edit_mode = Some(mode);
        self
    }

    /// Local models only: adds the rows this model's own files offer. Each option its chat template
    /// reads gets a row before the raw template-arguments table, and an MLX model's draft-model row
    /// cycles through the installed models that share its tokenizer. Reads files; never loads weights.
    pub fn with_model_files(mut self) -> Self {
        let options = template_options::detect(&self.profile.provider, &self.profile.model);
        let drafts = if self.profile.provider == "mlx" {
            local_server::draft_candidates(&self.profile.model)
        } else {
            Vec::new()
        };
        self.add_model_rows(options, drafts);
        self
    }

    fn add_model_rows(&mut self, options: Vec<TemplateOption>, drafts: Vec<String>) {
        if !drafts.is_empty()
            && let Some(row) = self.fields.iter_mut().find(|f| f.path == DRAFT_MODEL)
        {
            row.kind = Kind::Found(drafts);
            row.help = Cow::Borrowed(
                "A smaller installed model with the same tokenizer drafts tokens for speculative decoding; Left/Right picks one. Any value on this page replaces the global local_runtime for this model; Dial restarts its MLX server to apply it.",
            );
        }
        let Some(at) = self.fields.iter().position(|f| f.path == TEMPLATE_KWARGS) else {
            return;
        };
        self.fields
            .splice(at..at, options.into_iter().map(template_row));
    }

    /// The rows this page shows for its model. Raw TOML never appears: declared capabilities have
    /// their own rows, and template arguments are listed one by one.
    pub fn rows(&self) -> Vec<SettingsRow> {
        let mut rows = Vec::new();
        for field in self.fields.iter().filter(|f| f.path != "capabilities") {
            if field.path == TEMPLATE_KWARGS {
                rows.extend(self.extra_template_rows());
            }
            rows.push(self.row(field));
        }
        rows
    }

    fn row(&self, field: &Field) -> SettingsRow {
        let kind = match field.kind {
            Kind::Number { .. } => "number",
            Kind::Toggle => "toggle",
            Kind::Switch => "switch",
            Kind::Choice { .. } => "choice",
            // A value outside the found options can still be typed.
            Kind::Found(_) | Kind::Text => "text",
            Kind::Block => "block",
            Kind::List => "list",
            Kind::Toml => "arguments",
        };
        let optional = !matches!(
            field.kind,
            Kind::Switch
                | Kind::Choice {
                    optional: false,
                    ..
                }
        );
        let value = (kind != "arguments" && (!optional || self.is_override(field)))
            .then(|| self.value(&field.path))
            .flatten();
        let blocked = self.blocked(field);
        SettingsRow {
            path: field.path.to_string(),
            label: field.label.to_string(),
            section: field.section,
            help: field.help.to_string(),
            kind,
            options: self.choices(field),
            optional,
            range: match field.kind {
                Kind::Number {
                    min,
                    max,
                    step,
                    int,
                    ..
                } => Some(NumberRange {
                    min,
                    max,
                    step,
                    int,
                }),
                _ => None,
            },
            value: value.as_ref().map(plain),
            unsupported: blocked.map(|(reason, _)| reason),
            needs: blocked.and_then(|(_, needs)| needs),
        }
    }

    /// Saved template arguments that the model's template did not reveal a row for.
    fn extra_template_rows(&self) -> Vec<SettingsRow> {
        let saved = self.value(TEMPLATE_KWARGS);
        saved
            .iter()
            .filter_map(toml::Value::as_table)
            .flatten()
            .filter_map(|(name, value)| {
                let path = format!("{TEMPLATE_KWARGS}.{name}");
                (!self.fields.iter().any(|f| f.path == path)).then(|| SettingsRow {
                    path,
                    label: name.clone(),
                    section: "Chat template",
                    help: "A template argument you added. Reset removes it.".into(),
                    kind: "text",
                    options: Vec::new(),
                    optional: true,
                    range: None,
                    value: Some(plain(value)),
                    unsupported: None,
                    needs: None,
                })
            })
            .collect()
    }

    /// The validated profile with the row at `path` set from `text`; blank text resets it.
    pub fn edit(&self, path: &str, text: &str) -> anyhow::Result<ModelProfile> {
        let Some(field) = self
            .fields
            .iter()
            .find(|field| field.path == path && !matches!(field.kind, Kind::Toml))
        else {
            let name = path
                .strip_prefix(TEMPLATE_KWARGS)
                .and_then(|rest| rest.strip_prefix('.'))
                .filter(|_| self.fields.iter().any(|f| f.path == TEMPLATE_KWARGS))
                .ok_or_else(|| anyhow::anyhow!("{path} is not a setting of this model"))?;
            anyhow::ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
                "Use letters, numbers, - and _ in an argument name"
            );
            return self.profile_with(path, template_argument(text));
        };
        if !text.trim().is_empty()
            && let Some((reason, _)) = self.blocked(field)
        {
            anyhow::bail!("{reason}");
        }
        if let Kind::Number { min, max, int, .. } = field.kind
            && let Ok(number) = text.trim().parse::<f64>()
        {
            anyhow::ensure!(
                (min..=max).contains(&number),
                "Enter {} to {}",
                number_text(min, int),
                number_text(max, int)
            );
        }
        let quoted = matches!(
            field.kind,
            Kind::Text | Kind::Found(_) | Kind::Choice { bare: false, .. }
        );
        if matches!(field.kind, Kind::Block) && !text.trim().is_empty() {
            self.profile_with(path, Some(toml::Value::String(text.to_owned())))
        } else if quoted && !text.trim().is_empty() {
            self.profile_with(path, Some(toml::Value::String(text.trim().to_owned())))
        } else {
            self.candidate(path, text)
        }
    }

    fn table(&self) -> toml::Table {
        toml::Value::try_from(&self.profile)
            .expect("serializable model profile")
            .as_table()
            .unwrap()
            .clone()
    }

    fn value(&self, path: &str) -> Option<toml::Value> {
        let value = crate::config::schema::get(&self.table(), path).cloned();
        if path == GEMINI_CACHE {
            return Some(toml::Value::Boolean(value.is_some()));
        }
        value
    }

    fn is_override(&self, field: &Field) -> bool {
        match field.path.as_ref() {
            "capabilities" => false,
            "cache_retention" => self
                .value(&field.path)
                .is_some_and(|v| v.as_str() != Some("auto")),
            path if path == GEMINI_CACHE || path.starts_with("capabilities.") => {
                self.value(path).is_some_and(|v| {
                    !matches!(v.as_bool(), Some(false))
                        && !matches!(v.as_str(), Some("none" | "max-tokens"))
                        && v.as_array().is_none_or(|items| !items.is_empty())
                })
            }
            path => self.value(path).is_some(),
        }
    }

    fn unsupported(&self, field: &Field) -> Option<&'static str> {
        self.blocked(field).map(|(reason, _)| reason)
    }

    /// Why the row cannot take effect now, and the row to change first when that would help.
    fn blocked(&self, field: &Field) -> Option<(&'static str, Option<&'static str>)> {
        let profile = &self.profile;
        let c = &profile.capabilities;
        let provider = profile.provider.as_str();
        let runtime = profile.local_runtime.as_ref();
        let claude_thinks = matches!(
            c.reasoning,
            ReasoningApi::AnthropicBudget | ReasoningApi::AnthropicAdaptive
        ) && profile.thinking != Some(false);
        let path = field.path.as_ref();
        if provider == "chatgpt"
            && matches!(
                path,
                "temperature" | "top_p" | "max_tokens" | "cache_retention"
            )
        {
            return Some(("ChatGPT plans do not allow changing this.", None));
        }
        let blocked = match path {
            "temperature" if !c.temperature => (
                "Not declared as supported. If its API accepts temperature, turn that on under Model support.",
                Some("capabilities.temperature"),
            ),
            "top_p" if !c.top_p => (
                "Not declared as supported. If its API accepts top-p, turn that on under Model support.",
                Some("capabilities.top_p"),
            ),
            "temperature" | "top_p" if claude_thinks => (
                "Claude does not use this while thinking. Turn Thinking off first.",
                Some("thinking"),
            ),
            "reasoning_effort" | "thinking" | "thinking_budget"
                if c.reasoning == ReasoningApi::None =>
            {
                (
                    "Dial does not know how this model controls thinking. Choose its thinking controls under Model support.",
                    Some("capabilities.reasoning"),
                )
            }
            "reasoning_effort" if c.reasoning == ReasoningApi::GeminiBudget => (
                "This model uses a thinking budget instead of effort levels.",
                None,
            ),
            "reasoning_effort" if c.reasoning_efforts.is_empty() => (
                "Add the effort levels this model accepts under Model support.",
                Some("capabilities.reasoning_efforts"),
            ),
            "thinking" if self.choices(field).is_empty() => (
                "This model always thinks. Use Reasoning effort to control how much.",
                None,
            ),
            "thinking_budget"
                if !matches!(
                    c.reasoning,
                    ReasoningApi::AnthropicBudget | ReasoningApi::GeminiBudget
                ) =>
            {
                ("This model does not take a thinking budget.", None)
            }
            // These two cache by default and can only be switched off.
            "prompt_cache" if !c.prompt_cache && !matches!(provider, "anthropic" | "openai") => (
                "Prompt caching is not declared as supported for this model.",
                Some("capabilities.prompt_cache"),
            ),
            "cache_retention" if !c.prompt_cache && provider != "anthropic" => (
                "Prompt caching is not declared as supported for this model.",
                Some("capabilities.prompt_cache"),
            ),
            "local_sampling.stop" if self.vlm => (
                "This model runs through MLX-VLM, which ignores stop strings.",
                None,
            ),
            "local_sampling.seed" if !c.seed => (
                "Ignored until you turn on Accepts a seed under Model support.",
                Some("capabilities.seed"),
            ),
            "local_runtime.num_draft_tokens" if runtime.is_none_or(|r| r.draft_model.is_none()) => {
                ("Choose a draft model first.", Some(DRAFT_MODEL))
            }
            "local_runtime.kv_group_size" | "local_runtime.quantized_kv_start"
                if runtime.is_none_or(|r| r.kv_bits.is_none()) =>
            {
                ("Choose KV cache bits first.", Some("local_runtime.kv_bits"))
            }
            path if path.starts_with("gemini_cache.") && profile.gemini_cache.is_none() => {
                ("Turn on Explicit caching first.", Some(GEMINI_CACHE))
            }
            _ => return None,
        };
        Some(blocked)
    }

    /// The choices that would save now. Free-form rows return suggestions instead.
    fn choices(&self, field: &Field) -> Vec<String> {
        let (options, bare): (&[&str], bool) = match &field.kind {
            Kind::Toggle | Kind::Switch => (&["true", "false"], true),
            Kind::Choice { options, bare, .. } => (options, *bare),
            Kind::Found(options) => return options.clone(),
            Kind::List => {
                let known: &[&str] = match field.path.as_ref() {
                    "tools" => ModelProfile::suggested_tools(),
                    "capabilities.reasoning_efforts" => EFFORTS,
                    _ => &[],
                };
                return known.iter().map(|s| (*s).to_owned()).collect();
            }
            Kind::Number { .. } | Kind::Text | Kind::Block | Kind::Toml => return Vec::new(),
        };
        let current = self.value(&field.path).as_ref().map(plain);
        options
            .iter()
            .filter(|option| {
                if current.as_deref() == Some(**option) {
                    return true;
                }
                if field.path == "capabilities.reasoning" {
                    return reasoning_api_fits(&self.profile.provider, option);
                }
                // llama.cpp has only these two quantized cache types.
                if self.gguf && field.path == "local_runtime.kv_bits" {
                    return matches!(**option, "4" | "8");
                }
                let value = if bare {
                    (**option).to_owned()
                } else {
                    format!("\"{option}\"")
                };
                self.candidate(&field.path, &value).is_ok()
            })
            .map(|option| (*option).to_owned())
            .collect()
    }

    fn show_value(value: &toml::Value) -> String {
        match value {
            toml::Value::String(s) => s.clone(),
            toml::Value::Float(f) => number_text(*f, false),
            other => other.to_string().lines().collect::<Vec<_>>().join("; "),
        }
    }

    /// One line per declared capability in plain words, for the value column. The exact TOML stays
    /// one Enter away: opening the row loads it into the editor unchanged.
    fn capability_summary(value: &toml::Value) -> String {
        const LABELS: [(&str, &str); 11] = [
            ("vision", "Image input"),
            ("prompt_cache", "Prompt cache"),
            ("tools", "Tools"),
            ("reasoning", "Reasoning"),
            ("reasoning_efforts", "Reasoning efforts"),
            ("temperature", "Temperature"),
            ("top_p", "Top-p"),
            ("seed", "Seed"),
            ("strict_tools", "Strict tools"),
            ("parallel_tool_calls", "Parallel tool calls"),
            ("output_limit", "Output limit"),
        ];
        let Some(table) = value.as_table() else {
            return Self::show_value(value);
        };
        LABELS
            .iter()
            .map(|(key, label)| {
                let shown = match table.get(*key) {
                    None => "not declared".to_owned(),
                    Some(toml::Value::Boolean(true)) => "yes".to_owned(),
                    Some(toml::Value::Boolean(false)) => "no".to_owned(),
                    Some(toml::Value::Array(items)) if items.is_empty() => "none".to_owned(),
                    Some(toml::Value::Array(items)) => items
                        .iter()
                        .map(Self::show_value)
                        .collect::<Vec<_>>()
                        .join(", "),
                    Some(other) => Self::show_value(other),
                };
                format!("{label}: {shown}")
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Local models only: fills the suggestion list from the evidence recorded for this model. `base`
    /// carries the configuration (default edit grammar, side-model policy, global draft model); the
    /// profile being edited overrides it. Nothing is applied here.
    pub fn with_suggestions(mut self, user_dir: &Path, base: Current) -> Self {
        if !is_local_provider(&self.profile.provider) {
            return self;
        }
        // Unreadable evidence means no suggestions; it never blocks the settings page.
        let Ok(records) = local_evidence::read(user_dir) else {
            return self;
        };
        let key = local_evidence::model_key(&self.profile.provider, &self.profile.model);
        if let Some(evidence) = records.get(&key) {
            let current = self.current(base);
            self.suggestions = local_evidence::suggestions(evidence, &current);
        }
        self
    }

    fn current(&self, mut base: Current) -> Current {
        let profile = &self.profile;
        base.provider = profile.provider.clone();
        base.model = profile.model.clone();
        base.profile_context_window = profile.context_window;
        let sampling = profile.local_sampling.as_ref();
        base.presence_penalty = sampling.and_then(|s| s.presence_penalty);
        base.repetition_penalty = sampling.and_then(|s| s.repetition_penalty);
        base.keep_alive = profile.keep_alive.clone();
        base.draft_model = profile
            .local_runtime
            .as_ref()
            .and_then(|r| r.draft_model.clone())
            .or(base.draft_model);
        if let Some(mode) = profile.edit_mode {
            base.edit_mode = serde_json::to_value(mode)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or(base.edit_mode);
            base.edit_mode_pinned = true;
        }
        if profile.provider == "mlx" {
            base.draft_candidate = local_server::draft_candidates(&profile.model)
                .into_iter()
                .next();
        }
        base
    }

    /// Fields first, then the suggestion rows under their own heading.
    fn len(&self) -> usize {
        self.fields.len() + self.suggestions.len()
    }

    fn section_at(&self, cursor: usize) -> &'static str {
        self.fields.get(cursor).map_or("Suggestions", |f| f.section)
    }

    fn candidate(&self, field: &str, text: &str) -> anyhow::Result<ModelProfile> {
        if text.trim().is_empty() {
            return self.profile_with(field, None);
        }
        let list = self
            .fields
            .iter()
            .any(|f| f.path == field && matches!(f.kind, Kind::List));
        if list && !text.trim_start().starts_with('[') {
            let mut names: Vec<toml::Value> = Vec::new();
            for name in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                if !names.iter().any(|n| n.as_str() == Some(name)) {
                    names.push(name.into());
                }
            }
            anyhow::ensure!(!names.is_empty(), "Enter at least one name");
            return self.profile_with(field, Some(toml::Value::Array(names)));
        }
        let parsed: toml::Table = format!("value = {text}").parse().map_err(|_| {
            anyhow::anyhow!(
                "Not a valid value: numbers and true/false are bare, text needs \"quotes\""
            )
        })?;
        anyhow::ensure!(parsed.len() == 1, "Enter one value, not extra settings");
        let value = parsed
            .get("value")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Enter a value"))?;
        self.profile_with(field, Some(value))
    }

    /// The profile with `field` set to `value` (unset for `None`), if it still validates.
    fn profile_with(
        &self,
        field: &str,
        value: Option<toml::Value>,
    ) -> anyhow::Result<ModelProfile> {
        let mut table = self.table();
        let value = match value {
            Some(toml::Value::Boolean(on)) if field == GEMINI_CACHE => {
                on.then(|| toml::Value::Table(toml::Table::new()))
            }
            value => value,
        };
        let set = value.is_some();
        match value {
            Some(value) => {
                crate::config::schema::set(&mut table, field, value);
            }
            None => {
                crate::config::schema::unset(&mut table, field);
            }
        }
        let mut profile: ModelProfile = toml::Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| anyhow::anyhow!("{}", e.message()))?;
        settle_dependents(&mut profile, field, set);
        profile.validate()?;
        Ok(profile)
    }

    /// Enter on a suggestion row: a profile change saves the profile, a global key saves that config
    /// key. Either way the change is only staged here; it is removed from the list once saved.
    fn apply_suggestion(&mut self, index: usize) -> OverlayEvent {
        let Some(suggestion) = self.suggestions.get(index).cloned() else {
            return OverlayEvent::None;
        };
        let value = if suggestion.value.is_null() {
            None
        } else {
            match toml::Value::try_from(&suggestion.value) {
                Ok(value) => Some(value),
                Err(error) => {
                    self.message =
                        Some((format!("Suggestion is not a setting value: {error}"), true));
                    return OverlayEvent::None;
                }
            }
        };
        let what = format!("{} applied", suggestion.title);
        if suggestion.global {
            self.staged_suggestion = Some(index);
            self.pending = Some((self.profile.clone(), what));
            self.message = None;
            return match value {
                Some(value) => OverlayEvent::Set {
                    path: suggestion.path,
                    value,
                    scope: self.scope,
                },
                None => OverlayEvent::Unset {
                    path: suggestion.path,
                    scope: self.scope,
                },
            };
        }
        match self.profile_with(&suggestion.path, value) {
            Ok(profile) => {
                let value = toml::Value::try_from(&profile).expect("serializable model profile");
                self.staged_suggestion = Some(index);
                self.pending = Some((profile, what));
                self.message = None;
                OverlayEvent::Set {
                    path: format!("model_profiles.{}", self.name),
                    value,
                    scope: self.scope,
                }
            }
            Err(error) => {
                let message = error.to_string();
                self.message = Some((
                    message.lines().next().unwrap_or("Invalid value").to_owned(),
                    true,
                ));
                OverlayEvent::None
            }
        }
    }

    fn suggestion_detail(&self, index: usize, w: usize, ctx: &DrawCtx) -> Vec<Line<'static>> {
        let theme = ctx.theme;
        let Some(suggestion) = self.suggestions.get(index) else {
            return Vec::new();
        };
        let mut lines = vec![Line::from(fit(
            vec![chrome::label(
                theme,
                &format!(" Suggestion: {}", suggestion.title),
            )],
            w,
        ))];
        let rows = text::wrap_words(&suggestion.evidence, w.saturating_sub(2).max(8));
        for row in rows.iter().take(2) {
            lines.push(Line::from(fit(
                vec![Span::styled(
                    text::ellipsize(&format!(" {row}"), w, theme.ascii()),
                    theme.fg(Tok::Muted),
                )],
                w,
            )));
        }
        lines.push(Line::from(fit(
            vec![Span::styled(
                " Nothing changes until you apply it.",
                theme.fg(Tok::Muted),
            )],
            w,
        )));
        lines
    }

    fn suggestion_row(
        &self,
        index: usize,
        ctx: &DrawCtx,
        columns: &SettingColumns,
    ) -> Line<'static> {
        let theme = ctx.theme;
        let suggestion = &self.suggestions[index];
        let selected = self.fields.len() + index == self.cursor;
        let value = Span::styled(
            text::ellipsize(&suggestion.evidence, columns.value_width(), theme.ascii()),
            theme.fg(if selected { Tok::Accent } else { Tok::Muted }),
        );
        columns.row(
            theme,
            selected,
            " ",
            &suggestion.title,
            theme.fg(Tok::Text),
            [value],
        )
    }

    pub fn banner(&mut self, text: String, error: bool) {
        self.message = Some((text, error));
    }

    pub fn settled(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                if let Some((profile, what)) = self.pending.take() {
                    self.profile = profile;
                    let timing = if self.activate_profile {
                        "saved main profile · next request after active turn"
                    } else {
                        "saved selected-model profile · main selection unchanged"
                    };
                    self.message = Some((format!("{what} · {timing}"), false));
                }
                if let Some(index) = self.staged_suggestion.take()
                    && index < self.suggestions.len()
                {
                    self.suggestions.remove(index);
                    self.cursor = self.cursor.min(self.len() - 1);
                }
                self.editor = None;
            }
            Err(error) => {
                self.pending = None;
                self.staged_suggestion = None;
                self.message = Some((
                    error.lines().next().unwrap_or("Could not save").to_owned(),
                    true,
                ));
            }
        }
    }

    fn apply(&mut self, text: &str) -> OverlayEvent {
        let field = self.fields[self.cursor].clone();
        match self.candidate(&field.path, text) {
            Ok(profile) => {
                let what = if text.trim().is_empty() {
                    if field.path == "edit_mode" {
                        "Edit style reset to inherited grammar".to_owned()
                    } else {
                        format!("{} reset to default", field.label)
                    }
                } else {
                    format!("{} saved", field.label)
                };
                let value = toml::Value::try_from(&profile).expect("serializable model profile");
                self.pending = Some((profile, what));
                self.message = None;
                OverlayEvent::Set {
                    path: format!("model_profiles.{}", self.name),
                    value,
                    scope: self.scope,
                }
            }
            Err(error) => {
                let message = error.to_string();
                self.message = Some((
                    message.lines().next().unwrap_or("Invalid value").to_owned(),
                    true,
                ));
                OverlayEvent::None
            }
        }
    }

    /// Left/Right: cycle a choice or toggle, or nudge a number. Unset numbers start at a sensible value.
    fn step(&mut self, direction: i64) -> OverlayEvent {
        if self.cursor >= self.fields.len() {
            return OverlayEvent::None;
        }
        let field = self.fields[self.cursor].clone();
        let current = self.value(&field.path);
        let literal = match field.kind {
            Kind::Toggle => self.cycle(&field, current.as_ref(), true, true, direction),
            Kind::Switch => self.cycle(&field, current.as_ref(), false, true, direction),
            Kind::Choice { optional, bare, .. } => {
                self.cycle(&field, current.as_ref(), optional, bare, direction)
            }
            Kind::Found(_) => self.cycle(&field, current.as_ref(), true, false, direction),
            Kind::Number {
                min,
                max,
                step,
                start,
                int,
            } => Some(match current.as_ref().and_then(as_number) {
                None => number_text(start, int),
                Some(v) => number_text((v + step * direction as f64).clamp(min, max), int),
            }),
            Kind::Toml | Kind::Text | Kind::Block | Kind::List => return OverlayEvent::None,
        };
        self.apply(&literal.unwrap_or_default())
    }

    /// The next option after `current` as a TOML literal; `None` is the default slot of an
    /// optional choice. A current value outside the list starts from the beginning.
    fn cycle(
        &self,
        field: &Field,
        current: Option<&toml::Value>,
        optional: bool,
        bare: bool,
        direction: i64,
    ) -> Option<String> {
        let list = self.choices(field);
        // With nothing to pick, only the default slot is left.
        let lead = i64::from(optional || list.is_empty());
        let at = current
            .map(|value| match value {
                toml::Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .and_then(|text| list.iter().position(|option| *option == text))
            .map_or(0, |i| i as i64 + lead);
        let next = (at + direction).rem_euclid(list.len() as i64 + lead);
        (next >= lead).then(|| {
            let option = &list[(next - lead) as usize];
            if bare {
                option.clone()
            } else {
                toml::Value::String(option.clone()).to_string()
            }
        })
    }

    fn begin_edit(&mut self) -> OverlayEvent {
        let value = self.value(&self.fields[self.cursor].path);
        let shown = match self.fields[self.cursor].kind {
            Kind::Number { .. } | Kind::Toml => value.map(|v| v.to_string()),
            // Text rows, and found options where a value outside the list can still be typed.
            Kind::Text | Kind::Block | Kind::Found(_) | Kind::List => value.as_ref().map(plain),
            _ => return self.step(1),
        };
        let mut editor = Editor::default();
        editor.set(&shown.unwrap_or_default());
        self.editor = Some(editor);
        self.message = None;
        OverlayEvent::None
    }

    pub fn event(&mut self, event: &Event, keys: &Keymap) -> OverlayEvent {
        let input = FormInput {
            len: self.len(),
            page: self.page,
            editor: &mut self.editor,
            cursor: &mut self.cursor,
            message: &mut self.message,
            scope: &mut self.scope,
        };
        let code = match input.route(event, keys) {
            FormAction::None => return OverlayEvent::None,
            FormAction::Close => return OverlayEvent::Close,
            FormAction::Step(direction) => return self.step(direction),
            FormAction::Commit(text) => {
                // Text rows take what was typed; save it as a TOML string unless it is blank (reset).
                let plain = matches!(
                    self.fields[self.cursor].kind,
                    Kind::Text | Kind::Block | Kind::Found(_)
                );
                if plain && !text.trim().is_empty() {
                    return self.apply(&toml::Value::String(text.trim().to_owned()).to_string());
                }
                return self.apply(&text);
            }
            FormAction::Confirm => {
                if self.cursor >= self.fields.len() {
                    return self.apply_suggestion(self.cursor - self.fields.len());
                }
                return self.begin_edit();
            }
            FormAction::Reset => {
                if self.cursor < self.fields.len() && self.is_override(&self.fields[self.cursor]) {
                    return self.apply("");
                }
                self.message = Some((ALREADY_DEFAULT.into(), false));
                return OverlayEvent::None;
            }
            FormAction::Other(code) => code,
        };
        let section = self.section_at(self.cursor);
        if code == KeyCode::Tab {
            // Jump to the first row of the next section.
            if let Some(next) = self.fields.iter().position(|f| {
                f.section != section && {
                    self.fields.iter().position(|g| g.section == f.section) > Some(self.cursor)
                }
            }) {
                self.cursor = next;
            } else if self.cursor < self.fields.len() && !self.suggestions.is_empty() {
                self.cursor = self.fields.len();
            } else {
                self.cursor = 0;
            }
        } else if code == KeyCode::BackTab {
            // Jump to the start of this section, or of the previous one when already there.
            let first = self
                .fields
                .iter()
                .position(|f| f.section == section)
                .unwrap_or(0);
            let target = if self.cursor >= self.fields.len() {
                self.fields.len() - 1
            } else if self.cursor > first {
                first
            } else {
                first.saturating_sub(1)
            };
            let name = self.fields[target].section;
            self.cursor = self
                .fields
                .iter()
                .position(|f| f.section == name)
                .unwrap_or(0);
        } else {
            match code {
                KeyCode::Char('c') => return OverlayEvent::Action("open:providers".into()),
                KeyCode::Char('d') => return OverlayEvent::Action("open:context-defaults".into()),
                KeyCode::Char('g') => return OverlayEvent::Action("open:settings".into()),
                _ => {}
            }
        }
        self.message = None;
        OverlayEvent::None
    }

    pub fn draw(&mut self, frame: &mut Frame, ctx: &DrawCtx) {
        // A local model's id is its directory; the title names the model, the body keeps the path.
        let name = self
            .profile
            .model
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(&self.profile.model)
            .to_owned();
        let budget = usize::from(frame.area().width.saturating_sub(19));
        let caption = super::widgets::scope_caption(self.scope, &self.project_name, budget);
        let named = format!("{name} · {caption}");
        let name = if crate::ui::text::width(&named) <= budget {
            named
        } else {
            caption
        };
        panel(
            frame,
            ctx.theme,
            Section::Dial,
            "Model settings",
            &name,
            |width, height| self.compose(width, height, ctx),
        );
    }

    fn value_spans(
        &self,
        field: &Field,
        selected: bool,
        width: usize,
        ctx: &DrawCtx,
    ) -> Vec<Span<'static>> {
        let theme = ctx.theme;
        if selected && let Some(editor) = &self.editor {
            return editor_spans(theme, editor, width, false);
        }
        let value = self.value(&field.path);
        let custom = self.is_override(field);
        let shown = match &value {
            Some(v) if field.path == "capabilities" => Self::capability_summary(v),
            Some(v) if custom => text::one_line(&Self::show_value(v)),
            Some(v) if field.path == "cache_retention" => Self::show_value(v),
            _ if field.path == "edit_mode" => self.inherited_edit_mode.as_ref().map_or_else(
                || "inherited".to_owned(),
                |mode| format!("{mode} (inherited)"),
            ),
            _ => "default".to_owned(),
        };
        let adjustable = !matches!(
            field.kind,
            Kind::Toml | Kind::Text | Kind::Block | Kind::List
        );
        vec![setting_value(
            theme,
            shown,
            width,
            selected && adjustable,
            custom,
        )]
    }

    fn compose(&mut self, width: u16, height: u16, ctx: &DrawCtx) -> Vec<Line<'static>> {
        let (w, h) = (usize::from(width), usize::from(height));
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let theme = ctx.theme;
        let dim = theme.fg(Tok::Muted);
        let customs = self
            .fields
            .iter() // Model support rows describe the model; they are not the user's overrides.
            .filter(|f| f.section != "Model support" && self.is_override(f))
            .count();
        let mut out: Vec<Line<'static>> = Vec::new();
        out.push(Line::from(fit(
            vec![
                Span::styled(
                    format!(" {} {} ", self.profile.provider, theme.sym(Sym::Dot)),
                    theme.fg(Tok::Muted),
                ),
                Span::styled(
                    self.profile.model.clone(),
                    theme.fg(Tok::Accent).add_modifier(Modifier::BOLD),
                ),
            ],
            w,
        )));
        let summary = match customs {
            0 => "using inherited defaults".to_owned(),
            1 => "1 custom value".to_owned(),
            n => format!("{n} custom values"),
        };
        out.push(Line::from(fit(
            vec![Span::styled(
                format!(
                    " {} {} saves to {} settings · project: {} {} {}/{}",
                    summary,
                    theme.sym(Sym::Dot),
                    scope_name(self.scope),
                    self.project_name,
                    theme.sym(Sym::Dot),
                    self.cursor + 1,
                    self.len()
                ),
                dim,
            )],
            w,
        )));

        let detail_h = if h >= 20 {
            5
        } else if h >= 13 {
            3
        } else {
            0
        };
        let list_h = h.saturating_sub(2 + 1 + 1 + detail_h).max(1);
        self.page = list_h;

        let sections = self
            .fields
            .iter()
            .map(|f| f.section)
            .chain(std::iter::repeat_n("Suggestions", self.suggestions.len()));
        let rows = section_rows(sections, self.cursor, &mut self.scroll, list_h);

        let columns = SettingColumns::new(w, self.fields.iter().map(|f| f.label.as_ref()));
        for (section, index) in rows.iter().skip(self.scroll).take(list_h) {
            if let Some(name) = section {
                out.push(section_rule(theme, name, w));
                continue;
            }
            if *index >= self.fields.len() {
                out.push(self.suggestion_row(*index - self.fields.len(), ctx, &columns));
                continue;
            }
            let field = &self.fields[*index];
            let selected = *index == self.cursor;
            let blocked = self.unsupported(field).is_some();
            let label_style = if blocked {
                theme.fg(Tok::Dim)
            } else {
                theme.fg(Tok::Text)
            };
            let marker = if self.is_override(field) {
                theme.sym(Sym::Dot)
            } else {
                " "
            };
            let mut value = self.value_spans(field, selected, columns.value_width(), ctx);
            if blocked && !selected {
                value.push(Span::styled(" (unsupported)", dim));
            }
            out.push(columns.row(theme, selected, marker, &field.label, label_style, value));
        }
        while out.len() < 2 + list_h {
            out.push(Line::default());
        }

        if detail_h > 0 && self.cursor >= self.fields.len() {
            let mut lines = self.suggestion_detail(self.cursor - self.fields.len(), w, ctx);
            lines.truncate(detail_h);
            while lines.len() < detail_h {
                lines.push(Line::default());
            }
            out.extend(lines);
        } else if detail_h > 0 {
            let field = &self.fields[self.cursor];
            let accepts = match field.kind {
                Kind::Number { min, max, int, .. } => format!(
                    "Accepts {} to {}",
                    number_text(min, int),
                    number_text(max, int)
                ),
                Kind::Choice { optional, .. } => format!(
                    "Choose: {}",
                    self.choices(field).join(" · ")
                        + if !optional {
                            ""
                        } else if field.path == "edit_mode" {
                            " · inherit"
                        } else {
                            " · default"
                        }
                ),
                Kind::Found(_) => format!(
                    "Choose: {} · default; or type another value",
                    self.choices(field).join(" · ")
                ),
                Kind::Toggle => "Choose: on · off · default".to_owned(),
                Kind::Text | Kind::Block => "Type a value; blank resets to default".to_owned(),
                Kind::Switch => "Choose: on · off".to_owned(),
                Kind::List => "Type names separated by commas; blank resets to default".to_owned(),
                Kind::Toml => "Edit a TOML value; blank resets to default".to_owned(),
            };
            let footer = match self.unsupported(field) {
                Some(reason) => Line::from(fit(
                    vec![Span::styled(
                        format!(" {} {reason}", theme.sym(Sym::Cross2)),
                        theme.fg(Tok::Warning),
                    )],
                    w,
                )),
                None => Line::from(fit(vec![Span::styled(format!(" {accepts}"), dim)], w)),
            };
            out.extend(field_detail(
                theme,
                &field.label,
                &field.help,
                footer,
                detail_h,
                w,
            ));
        }

        out.push(form_status(theme, self.message.as_ref(), w));

        let extra: Vec<String> = if self.editor.is_some() {
            Vec::new()
        } else {
            vec![
                "d context defaults".to_owned(),
                "c connections / provider Headers".to_owned(),
                "g all settings".to_owned(),
            ]
        };
        out.push(form_footer(
            theme,
            ctx.keys,
            self.editor.is_some(),
            w,
            self.scope,
            &extra,
        ));
        out
    }
}
/// Settings that only make sense together change together, so one edit never leaves another
/// impossible to save. Only values the edit itself contradicts or requires are touched.
fn settle_dependents(profile: &mut ModelProfile, field: &str, set: bool) {
    let anthropic = matches!(
        profile.capabilities.reasoning,
        ReasoningApi::AnthropicBudget | ReasoningApi::AnthropicAdaptive
    );
    let budgeted = profile.capabilities.reasoning == ReasoningApi::AnthropicBudget;
    match field {
        "capabilities.reasoning" => {
            profile.thinking = None;
            profile.thinking_budget = None;
            profile.reasoning_effort = None;
        }
        "capabilities.reasoning_efforts" => {
            let efforts = &profile.capabilities.reasoning_efforts;
            profile.reasoning_effort = profile.reasoning_effort.filter(|e| efforts.contains(e));
        }
        "capabilities.temperature" if !profile.capabilities.temperature => {
            profile.temperature = None;
        }
        "capabilities.top_p" if !profile.capabilities.top_p => profile.top_p = None,
        "capabilities.prompt_cache" if !profile.capabilities.prompt_cache => {
            profile.prompt_cache = profile.prompt_cache.filter(|on| !on);
            profile.cache_retention = Default::default();
        }
        "reasoning_effort" if set && !anthropic => profile.thinking = None,
        "thinking" => match profile.thinking {
            Some(true) => {
                if budgeted && profile.thinking_budget.is_none() {
                    profile.thinking_budget = crate::llm::profiles::default_thinking_budget(
                        profile.max_tokens.filter(|n| *n > 0).unwrap_or(8192),
                    );
                }
                if anthropic {
                    profile.temperature = None;
                    profile.top_p = None;
                }
            }
            Some(false) => {
                profile.thinking_budget = None;
                if !anthropic {
                    profile.reasoning_effort = None;
                }
            }
            None if anthropic => profile.thinking_budget = None,
            None => {}
        },
        // Claude reads a budget only while thinking is explicitly on.
        "thinking_budget" if budgeted => {
            profile.thinking = set.then_some(true);
            if set {
                profile.temperature = None;
                profile.top_p = None;
            }
        }
        "thinking_budget" if set => profile.thinking = None,
        DRAFT_MODEL if !set => {
            if let Some(runtime) = &mut profile.local_runtime {
                runtime.num_draft_tokens = None;
            }
        }
        "local_runtime.kv_bits" if !set => {
            if let Some(runtime) = &mut profile.local_runtime {
                runtime.kv_group_size = None;
                runtime.quantized_kv_start = None;
            }
        }
        _ => {}
    }
}

/// Whether requests to `provider` can carry the thinking controls named `api`.
fn reasoning_api_fits(provider: &str, api: &str) -> bool {
    let prefix = match provider {
        "anthropic" => "anthropic-",
        "gemini" => "gemini-",
        "ollama" => "ollama-",
        "openai" | "chatgpt" | "openrouter" | "mlx" | "lm-studio" | "llama-cpp" => "openai-",
        _ => return true,
    };
    api == "none" || api.starts_with(prefix)
}

/// A template argument as typed: true, false and numbers keep their type, the rest is text.
fn template_argument(text: &str) -> Option<toml::Value> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(if let Ok(flag) = text.parse::<bool>() {
        flag.into()
    } else if let Ok(number) = text.parse::<i64>() {
        number.into()
    } else if let Some(number) = text.parse::<f64>().ok().filter(|n| n.is_finite()) {
        number.into()
    } else {
        text.into()
    })
}

/// A saved value as its row takes it back: bare text, and lists joined with commas.
fn plain(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => text.clone(),
        toml::Value::Array(items) => items.iter().map(plain).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// Providers that serve models from this machine or the LAN. Hosted providers never get suggestions.
fn is_local_provider(provider: &str) -> bool {
    matches!(provider, "mlx" | "lm-studio" | "ollama" | "llama-cpp")
}

pub(in crate::ui::overlay) fn as_number(value: &toml::Value) -> Option<f64> {
    match value {
        toml::Value::Integer(i) => Some(*i as f64),
        toml::Value::Float(f) => Some(*f),
        _ => None,
    }
}

/// Integers print bare; floats keep a decimal point so TOML reads them back as floats.
pub(in crate::ui::overlay) fn number_text(value: f64, int: bool) -> String {
    if int {
        return format!("{}", value.round() as i64);
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    let text = format!("{rounded}");
    if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    }
}

#[cfg(test)]
mod tests;
