//! Model-free LSP queries. This surface never grants process or mutation authority.
use crate::cli::out;
use crate::config::paths::Layout;
use crate::config::types::Config;
use crate::tools::Workspace;
use crate::tools::code::lsp::LspTool;
use crate::tools::integrations::ext::{Tool, ToolContext};
use anyhow::{Result, bail};
use clap::Args;
use serde_json::{Value, json};
use std::io::IsTerminal;

/// The queries this surface accepts; none starts a server, or changes anything.
const ACTIONS: [&str; 11] = [
    "status",
    "definition",
    "references",
    "hover",
    "implementation",
    "type_definition",
    "document_symbols",
    "workspace_symbols",
    "diagnostics",
    "completion",
    "signature_help",
];

#[derive(Args)]
pub struct LspArgs {
    /// What to ask.
    #[arg(default_value = "status", value_parser = clap::builder::PossibleValuesParser::new(ACTIONS))]
    action: String,
    /// File in the current workspace.
    path: Option<String>,
    /// Source line for a position-based query such as hover or definition.
    #[arg(long)]
    line: Option<u32>,
    /// Source column on the selected line.
    #[arg(long)]
    column: Option<u32>,
    /// Symbol name or search text for a workspace symbol query.
    #[arg(long)]
    query: Option<String>,
    /// Print JSON. An answer that is plain text comes as `{"result": …}`.
    #[arg(long)]
    json: bool,
}

pub fn run(layout: &Layout, config: &Config, args: &LspArgs) -> Result<i32> {
    let ws = Workspace::new(&layout.project_root)?;
    let result = query(
        &ws,
        config,
        &json!({"action": args.action, "path": args.path,
        "line": args.line, "column": args.column, "query": args.query}),
    )?;
    if args.json {
        let value = serde_json::from_str(&result).unwrap_or_else(|_| json!({"result": result}));
        out::json(&value)?;
    } else if args.action == "status" && std::io::stdout().is_terminal() {
        let status: Value = serde_json::from_str(&result)?;
        println!("{}", status_text(&status, args.path.as_deref()));
    } else {
        println!("{result}");
    }
    Ok(0)
}

/// `dial lsp` starts no server, so the useful answer is which ones a file would use.
fn status_text(status: &Value, path: Option<&str>) -> String {
    let Some(path) = path else {
        return "Language servers start when a session needs one.\n\
                See which ones a file uses: `dial lsp status <path>`"
            .to_owned();
    };
    if let Some(error) = status["candidates"]["error"].as_str() {
        return error.to_owned();
    }
    let names: Vec<_> = status["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if names.is_empty() {
        format!("No language server handles {path}.")
    } else {
        format!("{path} uses {}.", names.join(", "))
    }
}

pub(crate) fn validate(args: &Value) -> Result<()> {
    let Some(args) = args.as_object() else {
        bail!("lsp params must be an object");
    };
    if !args
        .get("action")
        .and_then(Value::as_str)
        .is_some_and(|action| ACTIONS.contains(&action))
    {
        bail!("this surface only accepts read-only LSP queries");
    }
    for (key, value) in args {
        let valid = match key.as_str() {
            "action" => true,
            "path" | "query" => value.is_null() || value.as_str().is_some_and(|s| !s.is_empty()),
            "line" | "column" => {
                value.is_null()
                    || value
                        .as_u64()
                        .is_some_and(|n| n > 0 && n <= u32::MAX.into())
            }
            _ => false,
        };
        if !valid {
            bail!("invalid LSP parameter: {key}");
        }
    }
    Ok(())
}

pub(crate) fn query(ws: &Workspace, config: &Config, args: &Value) -> Result<String> {
    query_with(&LspTool::new(&config.lsp), ws, config, args)
}

pub(crate) fn query_with(
    tool: &dyn Tool,
    ws: &Workspace,
    config: &Config,
    args: &Value,
) -> Result<String> {
    validate(args)?;
    let output = tool.call(
        &ToolContext {
            workspace: ws,
            config,
            mutation_authorizer: None,
            confirm: None,
        },
        args,
    );
    if output.is_error {
        bail!("{}", output.text);
    }
    Ok(output.text)
}

#[cfg(test)]
mod tests;
