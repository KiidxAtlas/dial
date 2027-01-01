//! Pure settings schema metadata shared across configuration, CLI help, RPC, and UI surfaces.
//!
//! Keeps value kinds, UI widget categories, paired-setting relationships, discovery search terms,
//! and credential-sensitivity classifications free of TOML, HTTP, or LLM runtime dependencies.

/// Static `(stored value, display label)` pairs for enum and choice settings.
pub type EnumValues = &'static [(&'static str, &'static str)];

/// Settings that form one valid override. Consumers still stage and publish changes themselves;
/// a bulk reset must review every stored partner rather than silently expanding its selection.
pub fn pair_partner(path: &str) -> Option<&'static str> {
    match path {
        "memory.semantic.embedding_base_url" => Some("memory.semantic.embedding_model"),
        "memory.semantic.embedding_model" => Some("memory.semantic.embedding_base_url"),
        _ => None,
    }
}

/// Goal-oriented discovery terms shared by every settings surface. These are static
/// metadata, never configured values (which may contain credentials).
pub fn search_terms(path: &str) -> &'static str {
    match path {
        "approval" => "stop asking fewer prompts permissions approval confirm confirmations",
        "sandbox.allow_network" => "stay offline no network internet privacy",
        "sandbox.mode" => "stay offline confinement isolation safety permissions",
        "sandbox.extra_write" | "extra_dirs" => {
            "allow directories folders writable paths permissions access"
        }
        "isolation.backend" => "isolate workers separate checkout workspace safety",
        "budget" => "spend less cost costs cheaper money spending limit budget",
        "thinking_auto" | "thinking_level" | "harness.max_tokens" => {
            "spend less faster cheaper reasoning thinking tokens latency"
        }
        "ui.notify" | "ui.notify_errors" | "ask.notify" => {
            "notifications alerts notify bell attention finished failure questions"
        }
        "providers" | "endpoint" | "provider" => {
            "connections connect credentials authentication login api server endpoint provider"
        }
        "mcp" => "connections connect mcp external tools servers integrations",
        "web" | "web.search_provider" => {
            "web search internet online api key exa brave tavily kagi google duckduckgo searxng"
        }
        "keys" => "keyboard shortcuts hotkeys bindings remap keys",
        "ui.theme" => "appearance colors colours dark light theme",
        path if path.starts_with("memory.") => {
            "memory remember forget recall knowledge facts previous sessions persistence"
        }
        path if path.starts_with("improve.") || path.starts_with("training.") => {
            "learning learn improve training fine tune finetune adaptation"
        }
        _ => "",
    }
}

/// Collections that may contain credentials never render their contents in settings panels.
pub fn is_sensitive(path: &str) -> bool {
    matches!(
        path,
        "secrets.values"
            | "mcp"
            | "telemetry"
            | "telemetry.headers"
            | "endpoint"
            | "providers"
            | "model_roles"
            | "model_favorites"
            | "model_presets"
            | "tools"
            | "hooks"
            | "dap"
            | "lsp"
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    /// A boolean, or `auto`, which the configuration resolves from the model it serves.
    AutoBool,
    /// `(stored value, label)` pairs, in cycling order.
    Enum(EnumValues),
    /// Suggested picker values for an open string domain (for example a model selector).
    Choice(EnumValues),
    Int {
        min: i64,
        max: i64,
        step: i64,
    },
    /// Auto follows the model; an integer sets a retained-context cap.
    AutoInt {
        min: i64,
        max: i64,
        step: i64,
    },
    Float {
        min: f64,
        max: f64,
        step: f64,
    },
    AutoFloat {
        min: f64,
        max: f64,
        step: f64,
    },
    Text,
    StringList,
    /// A TOML inline table, validated against the complete configuration before saving.
    Table,
    /// A complete TOML value, including arrays of tables and optional structured settings.
    /// The controller still deserializes and validates the complete configuration before saving.
    Toml,
    /// Names come from the theme manager (passed to `SettingsOverlay::new`).
    Theme,
}

/// Machine-readable discriminant of [`Kind`], serialized cleanly without `Debug` parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KindName {
    Bool,
    AutoBool,
    Enum,
    Choice,
    Int,
    AutoInt,
    Float,
    AutoFloat,
    Text,
    StringList,
    Table,
    Toml,
    Theme,
}

impl Kind {
    /// Machine-readable variant name for RPC/Desktop consumers.
    pub const fn name(self) -> KindName {
        match self {
            Self::Bool => KindName::Bool,
            Self::AutoBool => KindName::AutoBool,
            Self::Enum(_) => KindName::Enum,
            Self::Choice(_) => KindName::Choice,
            Self::Int { .. } => KindName::Int,
            Self::AutoInt { .. } => KindName::AutoInt,
            Self::Float { .. } => KindName::Float,
            Self::AutoFloat { .. } => KindName::AutoFloat,
            Self::Text => KindName::Text,
            Self::StringList => KindName::StringList,
            Self::Table => KindName::Table,
            Self::Toml => KindName::Toml,
            Self::Theme => KindName::Theme,
        }
    }

    /// Canonical UI widget category for this setting kind.
    pub const fn widget(self) -> &'static str {
        match self {
            Self::Bool => "toggle",
            Self::AutoBool | Self::Enum(_) | Self::Theme => "select",
            Self::Int { .. }
            | Self::AutoInt { .. }
            | Self::Float { .. }
            | Self::AutoFloat { .. } => "number",
            Self::StringList => "list",
            Self::Table | Self::Toml => "table",
            Self::Choice(_) | Self::Text => "text",
        }
    }

    /// Static `(value, label)` choices for `Enum` and `Choice` kinds.
    pub const fn choices(self) -> Option<EnumValues> {
        match self {
            Self::Enum(values) | Self::Choice(values) => Some(values),
            _ => None,
        }
    }
}
