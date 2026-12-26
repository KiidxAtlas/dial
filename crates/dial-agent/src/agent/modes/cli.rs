//! Launch-scoped overrides carried from CLI flags onto a running agent.
//!
//! Everything here is per-process: nothing is written to control state, so a
//! later launch without the flag behaves as before.

use std::collections::BTreeSet;
use std::time::Instant;

use anyhow::Result;

use crate::agent::Agent;
use crate::config::tools::selectors;

/// Name of the turn-completion tool. A `--tools` allowlist never removes it,
/// because a turn cannot end cleanly without it.
const FINISH: &str = "finish";

/// Overrides supplied on the command line for this process only.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// `--tools`: hard allowlist of tool names. `None` leaves tools unrestricted.
    pub tools: Option<BTreeSet<String>>,
    /// Plain text is the only reply format, including for turn completion.
    pub text_only: bool,
    /// Candidate provider names to validate against the actual startup registry.
    pub deferred_tools: BTreeSet<String>,
    /// `--read-only-dir`: process-local native read/search grants, never shell write grants.
    pub read_only_dirs: Vec<std::path::PathBuf>,
    /// `--skills` / `--no-skills`: visible skill names. `None` leaves skills unrestricted;
    /// `Some(empty)` withholds the catalog and the skill tools.
    pub skills: Option<BTreeSet<String>>,
    /// `--max-time`: wall-clock instant after which the next step stops the turn.
    pub deadline: Option<Instant>,
    /// `--system-prompt`: replaces the discovered SYSTEM.md guidance.
    pub system_prompt: Option<String>,
    /// `--append-system-prompt`: appended after the guidance.
    pub append_system_prompt: Option<String>,
    /// `--append-system-prompt-local`: replaces the appended text while the lean local profile
    /// applies, so it follows a model switch.
    pub append_system_prompt_local: Option<String>,
    /// `--system-prompt-template`: file whose template replaces the bundled system prompt body.
    pub system_prompt_template: Option<String>,
    /// `--advisor`: evidence-based review and one repair pass with the `coach` role. Never persisted.
    pub advisor: bool,
    /// `/advisor completion`: keep the advisor to the pre-completion review (no per-round notes).
    pub advisor_completion_only: bool,
    /// `--external-thinking`: private scratchpad reasoning. Never persisted.
    pub external_thinking: bool,
    /// Print mode (`dial -p`, piped input, `dial review`): nobody can answer or steer during the
    /// run, so `Agent::offered` keeps the interactive-session helpers loadable instead of sending
    /// their schemas with every request. Never persisted.
    pub unattended: bool,
    /// An unattended request on a service whose jobs outlive this one client.
    pub shared_unattended: bool,
}

impl Agent<'_> {
    /// Scope the unattended offer and completion policy to the active RPC turn only.
    pub fn set_shared_unattended(&mut self, active: bool) {
        self.modes.launch.unattended = active;
        self.modes.launch.shared_unattended = active;
    }

    /// Stores the per-process `--advisor` and `--external-thinking` overrides. Never persisted.
    pub fn set_launch_modes(&mut self, advisor: bool, external_thinking: bool) {
        self.modes.launch.advisor = advisor;
        self.modes.launch.external_thinking = external_thinking;
    }
}

impl Launch {
    /// Whether a tool may be offered to the model under these overrides.
    pub fn allows_tool(&self, name: &str) -> bool {
        if self.text_only {
            return false;
        }
        if matches!(name, "skill" | "skill_manage") && !self.any_skill_visible() {
            return false;
        }
        match &self.tools {
            None => true,
            Some(allowed) => {
                allowed.contains(name)
                    || (name == FINISH
                        && !restricts_owner(allowed.iter().map(String::as_str), FINISH))
            }
        }
    }

    /// Whether the named skill may be listed or loaded.
    pub fn skill_visible(&self, name: &str) -> bool {
        self.skills
            .as_ref()
            .is_none_or(|allowed| allowed.contains(name))
    }

    /// Whether any skill is visible; false means the skill tools are withheld.
    pub fn any_skill_visible(&self) -> bool {
        self.skills
            .as_ref()
            .is_none_or(|allowed| !allowed.is_empty())
    }

    /// Whether the `--max-time` deadline has passed.
    pub fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
}

pub(in crate::agent) fn restricts_owner<'a>(
    names: impl Iterator<Item = &'a str> + Clone,
    owner: &str,
) -> bool {
    let controller = crate::agent::run::tool_exposure::controller_name(owner);
    let successor = crate::tools::surface::facade::successor_of(controller);
    !names
        .clone()
        .any(|name| name == owner || name == controller || Some(name) == successor)
        && names.filter_map(selectors::scoped).any(|scope| {
            crate::agent::run::public_tools::routes().any(|route| {
                route.public == scope.public
                    && (route.owner == controller || Some(route.owner) == successor)
            })
        })
}

fn select_action<'a>(
    names: impl Iterator<Item = &'a str> + Clone,
    owner: &str,
    accepts: &impl Fn(selectors::ScopedAction) -> bool,
) -> bool {
    !restricts_owner(names.clone(), owner)
        || names
            .filter_map(selectors::scoped)
            .any(|scope| scope.owner == owner && accepts(scope))
}

impl Agent<'_> {
    pub(in crate::agent) fn has_scoped_selection(&self) -> bool {
        self.config
            .harness
            .tools
            .iter()
            .chain(&self.version.harness.tools)
            .chain(self.modes.launch.tools.iter().flatten())
            .any(|name| selectors::scoped(name).is_some())
    }

    pub(in crate::agent) fn scoped_owner(&self, owner: &str) -> bool {
        [&self.config.harness.tools, &self.version.harness.tools]
            .into_iter()
            .any(|tools| restricts_owner(tools.iter().map(String::as_str), owner))
            || self
                .modes
                .launch
                .tools
                .as_ref()
                .is_some_and(|tools| restricts_owner(tools.iter().map(String::as_str), owner))
    }

    fn selection_allows(
        &self,
        owner: &str,
        accepts: impl Fn(selectors::ScopedAction) -> bool,
    ) -> bool {
        [&self.config.harness.tools, &self.version.harness.tools]
            .into_iter()
            .all(|tools| select_action(tools.iter().map(String::as_str), owner, &accepts))
            && self.modes.launch.tools.as_ref().is_none_or(|tools| {
                select_action(tools.iter().map(String::as_str), owner, &accepts)
            })
    }

    pub(in crate::agent) fn scoped_offer_candidate(&self, owner: &str) -> bool {
        self.selection_allows(owner, |_| !self.hermetic)
    }

    pub(in crate::agent) fn scope_allows_route(
        &self,
        route: &crate::agent::run::public_tools::Route,
    ) -> bool {
        self.selection_allows(route.owner, |scope| {
            (scope.public, scope.action, scope.argument.tag())
                == (route.public, route.action, route.owner_action)
        })
    }

    /// Check the actual executable selector, never the model-facing name or prior offer alone.
    pub(in crate::agent) fn scope_allows_call(&self, call: &crate::llm::ToolCall) -> bool {
        self.selection_allows(&call.name, |scope| {
            !call.malformed_arguments && scope.argument.matches(&call.arguments)
        })
    }

    /// Apply launch overrides and rebuild the system prompt so they take effect
    /// before the next model request. Explicit prompt text replaces the discovered
    /// override; an absent value keeps whatever discovery found.
    pub fn set_launch(&mut self, launch: Launch) -> Result<()> {
        // Prefetch can still be registering servers when launch restrictions arrive.
        // Only an unresolved explicit MCP selector needs to wait for that pass.
        if launch.deferred_tools.iter().any(|name| {
            name.starts_with("mcp__")
                && !self.ext.contains(name)
                && !self.config.tools.contains_key(name)
        }) {
            self.ext.adopt_mcp(true);
        }
        let unknown: Vec<&str> = launch
            .deferred_tools
            .iter()
            .filter(|name| !self.ext.contains(name) && !self.config.tools.contains_key(*name))
            .map(String::as_str)
            .collect();
        anyhow::ensure!(
            unknown.is_empty(),
            "unknown tool(s) for --tools after provider registration: {}",
            unknown.join(", ")
        );
        let workspace = self
            .workspace
            .clone()
            .with_read_only_roots(&launch.read_only_dirs)?;
        if let Some(text) = &launch.system_prompt {
            self.parts.overrides.0 = Some(text.clone());
        }
        if let Some(text) = &launch.append_system_prompt {
            self.parts.overrides.1 = Some(text.clone());
        }
        if !launch.any_skill_visible() {
            self.parts.skills.clear();
        }
        if let Some(path) = &launch.system_prompt_template {
            self.set_system_prompt_template(std::path::Path::new(path))?;
        }
        self.workspace = workspace;
        self.modes.launch = launch;
        self.rebuild_system();
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod agent_tests;
