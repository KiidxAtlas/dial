//! Admission of finite native tool jobs. Only owned execution crosses into the background owner;
//! schemas, portable rules, hooks and exact-call approvals stay on the live controller.
use super::{CallbackSource, DispatchMode};
use crate::agent::*;

pub(super) fn is_github_run_watch(call: &ToolCall) -> bool {
    let (owner, args) = tools::surface::facade::owner_view(&call.name, &call.arguments);
    owner == "github" && args["op"] == "run_watch"
}

impl Agent<'_> {
    pub(super) fn start_background_tool(
        &mut self,
        backend: &mut Backend,
        call: &ToolCall,
        provenance: crate::agent::safety::approval::CallProvenance,
        ui: &mut dyn Ui,
    ) -> ToolOutput {
        let request = match tools::exec::background::tool_call_request(&call.arguments) {
            Ok(Some(request)) => request,
            Ok(None) => return ToolOutput::err("bg start requires a tool call"),
            Err(error) => return ToolOutput::err(error),
        };
        let (catalog, discovered_fresh) = if self.config.portable_rules.enabled {
            if let Some(cached) = self.context_rule_catalog.clone() {
                (cached, false)
            } else {
                let discovered = Arc::new(
                    self.layout
                        .as_ref()
                        .map(|layout| {
                            crate::agent::safety::rules::Catalog::discover(
                                layout,
                                self.workspace.root(),
                                &self.config.portable_rules,
                            )
                        })
                        .unwrap_or_default(),
                );
                self.context_rule_catalog = Some(discovered.clone());
                (discovered, true)
            }
        } else {
            (
                Arc::new(crate::agent::safety::rules::Catalog::default()),
                false,
            )
        };
        if discovered_fresh {
            for warning in &catalog.warnings {
                ui.notice(warning);
            }
        }
        let mut state = crate::agent::safety::rules::State::restore(&self.session.control_state());
        let mut regenerations = state.regenerations();
        let mut gate = crate::agent::safety::rules::CallbackGate::new(
            crate::agent::safety::rules::CallbackRules {
                catalog: &catalog,
                state: &mut state,
                agent: "main",
                regenerations: &mut regenerations,
                max_regenerations: self.config.portable_rules.max_regenerations,
            },
        );
        self.code_callback_mode(
            backend,
            crate::tools::integrations::ext::ToolCallback::Call {
                name: request.tool,
                arguments: request.arguments,
            },
            ui,
            &mut gate,
            CallbackSource {
                owner: "bg",
                provenance,
                mode: DispatchMode::Background { name: request.name },
            },
        )
    }

    pub(super) fn launch_background_tool(
        &mut self,
        call: &ToolCall,
        name: Option<String>,
    ) -> ToolOutput {
        if self.trusted_github_run_watch(call) {
            return self.launch_github_run_watch(call, name);
        }
        let Some(make_registry) = self.ext.background_tool_registry(&call.name) else {
            return ToolOutput::err("background operation is no longer available");
        };
        // Do not capture the bg registry: that would retain the job owner while a provider runs.
        let workspace = self.workspace.clone();
        let config = self.effective_config().clone();
        let call = call.clone();
        let job = tools::exec::background::ToolJob {
            name,
            command: format!("tool: {}", call.name),
            work: Box::new(move |cancel| {
                let registry = make_registry(cancel.clone());
                // No borrowed mutation or confirmation authority survives the launch. If an
                // opted-in operation discovers another prerequisite it must fail closed.
                tools::exec::execution::native_read(
                    &ToolContext {
                        workspace: &workspace,
                        config: &config,
                        mutation_authorizer: None,
                        confirm: None,
                    },
                    &registry,
                    &call.name,
                    &call.arguments,
                    &|_| {},
                    &cancel,
                )
                .unwrap_or_else(|| ToolOutput::err("background native operation is unavailable"))
            }),
        };
        match tools::exec::execution::adopt_into(
            &self.ext,
            tools::exec::background::AdoptedJob::Tool(job),
        ) {
            Ok(name) => ToolOutput::structured(json!({"name":name,"state":"running"})),
            Err(error) => ToolOutput::err(error),
        }
    }

    pub(super) fn trusted_github_run_watch(&self, call: &ToolCall) -> bool {
        is_github_run_watch(call)
            && self.ext.origin("github") == Some(tools::surface::catalog::Origin::Native)
            && self
                .ext
                .get(&call.name)
                .is_some_and(|tool| tool.supports_background(&call.arguments))
    }

    fn launch_github_run_watch(&mut self, call: &ToolCall, name: Option<String>) -> ToolOutput {
        use tools::exec::background::{AdoptedJob, StreamingToolJob};
        let Some(make_registry) = self.ext.background_tool_registry(&call.name) else {
            return ToolOutput::err("GitHub Actions watcher is no longer available");
        };
        let workspace = self.workspace.clone();
        let config = self.effective_config().clone();
        let call = call.clone();
        let job = StreamingToolJob {
            name,
            command: "GitHub Actions watch".into(),
            work: Box::new(move |cancel, emit| {
                let registry = make_registry(cancel.clone());
                tools::exec::execution::native_read(
                    &ToolContext {
                        workspace: &workspace,
                        config: &config,
                        mutation_authorizer: None,
                        confirm: None,
                    },
                    &registry,
                    &call.name,
                    &call.arguments,
                    emit,
                    &cancel,
                )
                .unwrap_or_else(|| ToolOutput::err("GitHub Actions watcher is unavailable"))
            }),
        };
        match tools::exec::execution::adopt_into(&self.ext, AdoptedJob::StreamingTool(job)) {
            Ok(name) => ToolOutput::structured(json!({
                "name":name,"state":"running",
                "message":"Watching CI in the background. Individual failures arrive before the final result; investigate them without waiting for sibling jobs. This is not a CI verdict."
            })),
            Err(error) => ToolOutput::err(error),
        }
    }
}

#[cfg(test)]
mod tests;
