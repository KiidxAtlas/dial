//! Model-facing controls for the current workspace's branch-scoped experiment.
pub mod experiment;

use crate::config::types::Config;
use crate::tools::{
    ToolOutput,
    integrations::ext::{Tool, ToolContext, ToolEvent},
    tool_schema,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

pub fn tools(config: &Config) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(AutoresearchTool {
        root: config.project_root.clone(),
        state: config.state_dir.join("autoresearch"),
    })]
}
struct AutoresearchTool {
    root: PathBuf,
    state: PathBuf,
}
impl Tool for AutoresearchTool {
    fn name(&self) -> &str {
        "autoresearch"
    }
    fn serves_root(&self, root: &std::path::Path) -> bool {
        root == self.root
    }
    fn schema(&self) -> Value {
        tool_schema(
            "autoresearch",
            "Manage a benchmark experiment for this workspace. Actions: init (name, benchmark, metric, maximize), run, log, notes (text), status. Benchmarks run in the strict sandbox.",
            json!({"action":{"type":"string","enum":["init","run","log","notes","status"]},"name":{"type":"string","description":"init: experiment name."},"benchmark":{"type":"string","description":"init: benchmark shell command."},"metric":{"type":"string","description":"init: metric label/regex."},"maximize":{"type":"boolean","description":"init: true to maximize metric (default true)."},"text":{"type":"string","description":"notes: markdown notes text."}}),
            &["action"],
        )
    }
    fn needs_approval(&self, args: &Value) -> bool {
        matches!(args["action"].as_str(), Some("init" | "run" | "notes"))
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
        self.execute(ctx, args, &AtomicBool::new(false))
    }
    fn call_streaming(
        &self,
        ctx: &ToolContext,
        args: &Value,
        _on_event: &(dyn Fn(ToolEvent) + Sync),
        cancel: &AtomicBool,
    ) -> ToolOutput {
        self.execute(ctx, args, cancel)
    }
}

impl AutoresearchTool {
    fn execute(&self, ctx: &ToolContext, args: &Value, cancel: &AtomicBool) -> ToolOutput {
        let result = (|| -> anyhow::Result<String> {
            anyhow::ensure!(
                ctx.workspace.root() == self.root,
                "autoresearch experiment belongs to another workspace"
            );
            match args["action"].as_str().unwrap_or("status") {
                "init" => {
                    let e = experiment::init(
                        &self.root,
                        &self.state,
                        args["name"].as_str().unwrap_or(""),
                        args["benchmark"].as_str().unwrap_or(""),
                        args["metric"].as_str().unwrap_or(""),
                        args["maximize"].as_bool().unwrap_or(true),
                    )?;
                    Ok(format!("Initialized {} on {}", e.name, e.branch))
                }
                "run" => {
                    let r = experiment::run_in_with_cancel(
                        ctx.workspace,
                        &self.state,
                        experiment::BENCHMARK_TIMEOUT,
                        cancel,
                    )?;
                    Ok(format!(
                        "metric={} {}\n{}",
                        r.metric,
                        if r.kept { "best" } else { "not best" },
                        r.output
                    ))
                }
                "log" => Ok(experiment::log(&self.state)?
                    .into_iter()
                    .map(|r| {
                        format!(
                            "#{} {} {} {}",
                            r.id,
                            r.metric,
                            if r.kept { "best" } else { "" },
                            r.commit
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")),
                "notes" => {
                    let Some(t) = args["text"].as_str() else {
                        anyhow::bail!("notes requires text");
                    };
                    experiment::update_notes(&self.state, t)?;
                    Ok("Notes updated".into())
                }
                "status" => Ok(experiment::current(&self.state)?
                    .map(|e| format!("{} · {} · {}", e.name, e.metric, e.branch))
                    .unwrap_or_else(|| "No experiment initialized".into())),
                action => anyhow::bail!("unknown autoresearch action: {action}"),
            }
        })();
        match result {
            Ok(text) => ToolOutput::ok(text),
            Err(e) => ToolOutput::err(crate::tools::surface::action_contract::append_contract(
                "autoresearch",
                &self.schema(),
                args,
                AUTORESEARCH_CONTRACTS,
                format!("{e:#}"),
            )),
        }
    }
}

const AUTORESEARCH_CONTRACTS: &[crate::tools::surface::action_contract::ActionContract] = &[
    crate::tools::surface::action_contract::ActionContract {
        action: "init",
        required: &["name", "benchmark", "metric"],
        optional: &["maximize"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "run",
        required: &[],
        optional: &[],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "log",
        required: &[],
        optional: &[],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "notes",
        required: &["text"],
        optional: &[],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "status",
        required: &[],
        optional: &[],
        note: "",
    },
];
