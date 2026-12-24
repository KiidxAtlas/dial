//! One opportunity to look for an eligible tool before accepting a capability denial.
use crate::agent::verify::reply_signals::denies_capability;

#[derive(Default)]
pub(in crate::agent) struct CapabilitySearch {
    searched: bool,
    reminded: bool,
}

impl CapabilitySearch {
    /// The model called `tool_search` or `tool_load` during this instruction.
    pub(in crate::agent) fn searched(&mut self) {
        self.searched = true;
    }

    /// Spend the reminder only for a capability denial with something eligible left to load.
    pub(in crate::agent) fn reminder(
        &mut self,
        answer: &str,
        loadable_tools: bool,
    ) -> Option<&'static str> {
        if self.searched || self.reminded || !loadable_tools || !denies_capability(answer) {
            return None;
        }
        self.reminded = true;
        Some(REMINDER)
    }
}

const REMINDER: &str = "Your answer says a capability is unavailable, but you have not searched the tool catalog this turn. Use `tools` action=discover with a query for the capability you need. If eligible, use `tools` action=load with its exact label in names before calling it. If nothing fits, report what you searched for and why it still cannot be done.";

#[cfg(test)]
mod tests;

impl crate::agent::Agent<'_> {
    /// The draft already passed outcome reconciliation. This is a behavior reminder,
    /// not another evidence gate; the existing tool offer remains authoritative.
    pub(in crate::agent) fn capability_search_reminder(
        &self,
        state: &mut CapabilitySearch,
        answer: &str,
        offered: &[String],
    ) -> Option<&'static str> {
        let loadable_tools = !self.hermetic
            && self.guards_active()
            && self.lean_recovery_route()
            && self.stop_boundary().is_none()
            && offered.iter().any(|name| name == "tool_search")
            && self
                .catalog()
                .iter()
                .any(|name| !offered.contains(name) && self.tool_eligible(name));
        state.reminder(answer, loadable_tools)
    }
}
