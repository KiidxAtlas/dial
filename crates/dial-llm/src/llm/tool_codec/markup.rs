//! Streaming healer for leaked reasoning tags, owned by the standalone `dial-tool-calls` crate.
pub(crate) use dial_tool_calls::{Healer, ReasoningFraming};

/// Remove leaked control markup from an already accumulated reply while retaining routed reasoning.
#[cfg(test)]
pub(crate) fn rewrite(text: &str) -> (String, String) {
    Healer::default().rewrite(text)
}

#[cfg(test)]
mod tests;
