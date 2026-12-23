//! Controller for the separately authorized project-memory source in ranked workspace search.
use crate::agent::safety::approval::{self, CallProvenance};
use crate::agent::{Agent, ToolCall, ToolContext, ToolOutput, Ui};
use crate::llm::provider::Backend;
use crate::tools::code::navigation::{
    MEMORY_MAX_BYTES, RankedSources, SearchSourceFailure as Failure, SourceResult,
};
use serde_json::{Value, json};

pub(in crate::agent) fn memory_permission_calls(
    call: &ToolCall,
    sources: RankedSources,
) -> [ToolCall; 2] {
    let args = json!({"query":call.arguments["query"], "limit":sources.memory_limit(), "max_bytes":MEMORY_MAX_BYTES});
    let mut legacy_args = args.clone();
    legacy_args["action"] = json!("recall");
    legacy_args["scope"] = json!("project");
    [
        ToolCall {
            name: "memory".into(),
            arguments: legacy_args,
            ..call.clone()
        },
        ToolCall {
            name: crate::agent::run::public_tools::memory::SEARCH_OWNER.into(),
            arguments: args,
            ..call.clone()
        },
    ]
}

impl Agent<'_> {
    pub(super) fn run_ranked_search(
        &mut self,
        backend: &mut Backend,
        call: &ToolCall,
        ui: &mut dyn Ui,
        provenance: CallProvenance,
        memory_offered: bool,
    ) -> ToolOutput {
        let sources = match RankedSources::parse(&call.arguments) {
            Ok(Some(sources)) => sources,
            Ok(None) => return ToolOutput::err("missing ranked search sources"),
            Err(error) => return ToolOutput::err(error),
        };
        let workspace = sources
            .workspace()
            .then(|| self.ranked_workspace(backend, &sources.workspace_args(&call.arguments), ui));
        if self.interrupt.load(std::sync::atomic::Ordering::SeqCst) {
            return crate::agent::interrupted_tool();
        }
        let memory = sources
            .project_memory()
            .then(|| self.ranked_project_memory(call, sources, provenance, memory_offered, ui));
        if self.interrupt.load(std::sync::atomic::Ordering::SeqCst) {
            return crate::agent::interrupted_tool();
        }
        sources.render(workspace, memory)
    }

    fn ranked_workspace(
        &mut self,
        backend: &mut Backend,
        args: &Value,
        ui: &mut dyn Ui,
    ) -> ToolOutput {
        match crate::agent::model::roles::retrieval_request(
            &self.workspace,
            "find",
            args,
            &self.interrupt,
        ) {
            Ok(Some(request)) => self.run_semantic_find(backend, args, request, ui),
            Err(error) => ToolOutput::err(error),
            Ok(None) => {
                let Some(find) = self.ext.get("find") else {
                    return ToolOutput::err("workspace search is unavailable");
                };
                let workspace = &self.workspace;
                let config = self.effective_config();
                super::blocking_with_heartbeat(ui, || {
                    find.call(
                        &ToolContext {
                            workspace,
                            config,
                            mutation_authorizer: None,
                            confirm: None,
                        },
                        args,
                    )
                })
                .unwrap_or_else(|error| ToolOutput::err(format!("{error:#}")))
            }
        }
    }

    fn ranked_project_memory(
        &self,
        call: &ToolCall,
        sources: RankedSources,
        provenance: CallProvenance,
        memory_offered: bool,
        ui: &mut dyn Ui,
    ) -> SourceResult {
        if !memory_offered
            || !self.tool_eligible("memory")
            || !self.supports_project_memory_search()
        {
            return Err(Failure::unavailable(
                "project memory is not offered or no local project bank is active",
            ));
        }
        if provenance != CallProvenance::Structured {
            return Err(Failure::refused(
                "a recovered call does not grant access to an additional source",
            ));
        }
        let [recall, search] = memory_permission_calls(call, sources);
        let root = self.workspace.root();
        if [&recall, &search].into_iter().any(|call| {
            approval::denied_by_rule(&self.always, call, root)
                || approval::asked_by_rule(&self.always, call, root).is_some()
        }) {
            return Err(Failure::refused(
                "project memory is denied or requires separate approval",
            ));
        }
        // Do not bypass a hook configured for an explicit memory operation. A ranked search
        // does not authorize running that hook as a nested operation or accepting its rewrites.
        if [&recall, &search].into_iter().any(|call| {
            ["pre_tool_use", "post_tool_use"].into_iter().any(|event| {
                crate::agent::safety::hooks::wanted_for_tool(self.tool_hooks(), event, &call.name)
            })
        }) {
            return Err(Failure::refused(
                "project memory requires an explicit call under current hook policy",
            ));
        }
        // A worker holds no rules of its own: its owner's rules decide about the extra source.
        if let Some(crate::agent::ui::surface::Owner(owner)) = ui.owner() {
            for permission in [&recall, &search] {
                owner
                    .authorize_from(
                        permission,
                        "Read saved facts from the current project only",
                        (false, self.workspace.shell_policy()),
                        CallProvenance::AuxiliaryRead,
                        &self.interrupt,
                    )
                    .map_err(|_| {
                        Failure::refused("project memory is denied or requires separate approval")
                    })?;
            }
        }
        let result = self.search_project_memory(&search.arguments);
        result.data.ok_or_else(|| Failure::failed(result.text))
    }
}

#[cfg(test)]
mod tests;
