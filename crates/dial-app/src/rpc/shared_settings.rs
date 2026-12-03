//! Validate saved layers for the redacted MCP inventory without leaking config values.
use super::coded;
use crate::config::paths::Layout;
use crate::config::tools::selectors;
use crate::config::types::{Approval, Config};
use anyhow::Result;
use dial_protocol::ErrorCode;

fn refused() -> anyhow::Error {
    coded(ErrorCode::Refused, "Invalid saved permission settings; inspect the local settings layers")
}

/// Reject shadowed malformed permission values and ambiguous aliases before layer merging.
fn validate_layers(layers: &[toml::Table; 2], overlay: &toml::Table) -> Result<()> {
    for layer in layers.iter().chain([overlay]) {
        if layer.contains_key("harness.tools")
            || layer
                .get("approval")
                .is_some_and(|a| !a.as_str().is_some_and(|s| Approval::NAMES.contains(&s)))
        {
            return Err(refused());
        }
        if let Some(harness) = layer
            .get("harness")
            .map(|v| v.as_table().ok_or_else(refused))
            .transpose()?
        {
            if let Some(tools) = harness.get("tools") {
                let mut seen = std::collections::HashSet::new();
                for value in tools.as_array().ok_or_else(refused)? {
                    let name = value.as_str().ok_or_else(refused)?;
                    if name.is_empty()
                        || name.trim() != name
                        || selectors::equivalent_owner(name).is_some()
                        || selectors::scoped(name).is_some_and(|scope| scope.selector != name)
                        || !seen.insert(name)
                    {
                        return Err(refused());
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn resolve(
    layout: &Layout,
    layers: &[toml::Table; 2],
    overlay: &toml::Table,
) -> Result<Config> {
    validate_layers(layers, overlay)?;
    // Do not relay saved config values, provider URLs, or credentials in diagnostics.
    Config::from_layers(layout, &layers[0], &layers[1], overlay).map_err(|_| {
        coded(
            ErrorCode::InvalidParams,
            "Invalid saved configuration; inspect the local settings layers",
        )
    })
}

pub(super) fn safe_error(error: anyhow::Error) -> anyhow::Error {
    if error.is::<super::RequestError>() {
        error
    } else {
        coded(
            ErrorCode::InvalidParams,
            "Cannot validate saved settings; inspect the local settings layers",
        )
    }
}
