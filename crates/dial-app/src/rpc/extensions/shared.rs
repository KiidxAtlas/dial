//! Redacted inventory of configured MCP servers, without connecting to them.
use crate::app::{mcp_scope_in, valid_server_name};
use crate::config::{paths::Layout, settings_store::with_locked_layers};
use crate::rpc::{ErrorCode, coded, settings, shared_settings};
use anyhow::Result;
use serde_json::{Value, json};

fn entry<'a>(layer: &'a toml::Table, name: &str) -> Option<&'a toml::Value> {
    layer.get("mcp")?.as_table()?.get(name)
}

/// Read the locked settings layers and launch overlay without exposing raw definitions.
/// An exact lookup also works when the bounded list has more entries than displayed.
pub(in crate::rpc) fn inventory(
    layout: &Layout,
    overlay: &toml::Table,
    params: &Value,
) -> Result<Value> {
    use crate::config::types::McpTransport;
    const LIMIT: usize = 200;

    let invalid = || {
        coded(
            ErrorCode::InvalidParams,
            "Expected no parameters or one exact MCP server name",
        )
    };
    let name = match params {
        Value::Null => None,
        Value::Object(fields) if fields.is_empty() => None,
        Value::Object(fields) if fields.len() == 1 => Some(
            fields
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| valid_server_name(name))
                .ok_or_else(invalid)?,
        ),
        _ => return Err(invalid()),
    };
    with_locked_layers(layout, |layers| {
        let saved = shared_settings::resolve(layout, layers, overlay)?;
        let mut servers = saved.mcp.iter().filter(|(id, _)| {
            valid_server_name(id) && name.is_none_or(|name| name == id.as_str())
                && (entry(overlay, id).is_some() || layers.iter().any(|layer| entry(layer, id).is_some()))
        });
        let rows: Vec<_> = servers.by_ref().take(LIMIT).map(|(name, server)| {
            let scope = if entry(overlay, name).is_some() {
                "launch"
            } else {
                settings::scope_name(mcp_scope_in(&layers[1], name))
            };
            let transport = match (&server.url, server.transport, server.program.as_os_str().is_empty()) {
                (Some(_), Some(McpTransport::Sse), _) => "sse",
                (Some(_), _, _) => "http",
                (None, _, false) => "stdio",
                (None, _, true) => "unconfigured",
            };
            json!({"name": name, "scope": scope, "enabled": server.enabled, "transport": transport,
                "sandbox": server.sandbox, "trust_read_only_hint": server.trust_read_only_hint})
        }).collect();
        if name.is_some() && rows.is_empty() {
            return Err(coded(ErrorCode::Refused, "No configured MCP server with that name"));
        }
        Ok(json!({"servers": rows, "truncated": servers.next().is_some()}))
    }).map_err(shared_settings::safe_error)
}
