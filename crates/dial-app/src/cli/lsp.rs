//! Model-free LSP queries. This surface never grants process or mutation authority.
use crate::config::paths::Layout;
use crate::config::types::Config;
use crate::tools::Workspace;
use crate::tools::code::lsp::LspTool;
use crate::tools::integrations::ext::{Tool, ToolContext};
use anyhow::{Result, bail};
use clap::Args;
use serde_json::{Value, json};

#[derive(Args)]
pub struct LspArgs {
    /// A read-only LSP action (for example status, hover, or definition).
    action: String,
    /// File in the current workspace.
    path: Option<String>,
    #[arg(long)]
    line: Option<u32>,
    #[arg(long)]
    column: Option<u32>,
    #[arg(long)]
    query: Option<String>,
}

pub fn run(layout: &Layout, config: &Config, args: &LspArgs) -> Result<i32> {
    let ws = Workspace::new(&layout.project_root)?;
    let result = query(
        &ws,
        config,
        &json!({"action": args.action, "path": args.path,
        "line": args.line, "column": args.column, "query": args.query}),
    );
    match result {
        Ok(text) => {
            println!("{text}");
            Ok(0)
        }
        Err(error) => {
            eprintln!("{error}");
            Ok(1)
        }
    }
}

pub(crate) fn validate(args: &Value) -> Result<()> {
    let Some(args) = args.as_object() else {
        bail!("lsp params must be an object");
    };
    if !matches!(
        args.get("action").and_then(Value::as_str),
        Some(
            "status"
                | "definition"
                | "references"
                | "hover"
                | "implementation"
                | "type_definition"
                | "document_symbols"
                | "workspace_symbols"
                | "diagnostics"
                | "completion"
                | "signature_help"
        )
    ) {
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
mod tests {
    use super::*;

    #[test]
    fn status_is_model_free_and_effectful_actions_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let ws = Workspace::new(root.path()).unwrap();
        let config = Config::default();
        let text = query(&ws, &config, &json!({"action":"status", "path":"main.rs"})).unwrap();
        let status: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(status["starts_servers"], false);
        for action in [
            "reload",
            "request",
            "rename",
            "format",
            "execute_command",
            "code_action_apply",
        ] {
            assert!(
                query(&ws, &config, &json!({"action":action})).is_err(),
                "{action}"
            );
        }
    }
}
