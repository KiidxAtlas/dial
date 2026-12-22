//! `[eval]` settings for the evaluation tool.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EvalLanguage {
    #[default]
    Python,
    JavaScript,
    Both,
}

impl EvalLanguage {
    /// Default for unlabelled cells, status and reset. Both keeps Python first.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Python | Self::Both => "py",
            Self::JavaScript => "js",
        }
    }

    /// Tags advertised to the model, in preference order.
    pub const fn offered(self) -> &'static [&'static str] {
        match self {
            Self::Python => &["py"],
            Self::JavaScript => &["js"],
            Self::Both => &["py", "js"],
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EvalConfig {
    /// Selects the model-facing language prompt and default interpreter.
    pub default_language: EvalLanguage,
    /// `node` prefers the release-bundled runtime; explicit overrides must be operator-owned.
    pub node: String,
    /// Whole-operation cap; zero disables the cap, not cancellation or containment.
    pub timeout_secs: u64,
    /// Portable data/binary helpers; disable in a fresh session for an eval API ablation.
    pub portable_helpers: bool,
    pub auto_offer: bool,
    pub parallel_batches: bool,
}

impl Default for EvalConfig {
    fn default() -> Self {
        Self {
            default_language: EvalLanguage::default(),
            node: "node".into(),
            timeout_secs: 0,
            portable_helpers: true,
            auto_offer: true,
            parallel_batches: true,
        }
    }
}
