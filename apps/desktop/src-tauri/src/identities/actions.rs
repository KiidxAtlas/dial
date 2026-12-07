//! Saved prompts run in the active Desktop chat, with that chat's ordinary approvals.
use super::{Store, now_ms};
use serde::{Deserialize, Serialize};

// ECMAScript Date range; the editor must be able to display and edit saved dates.
const MAX_SCHEDULED_AT: i64 = 8_640_000_000_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdentityAction {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub prompt: String,
    pub on_load: bool,
    pub every_minutes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionDraft {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub on_load: bool,
    pub every_minutes: Option<u32>,
    pub scheduled_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionRun {
    pub identity_id: String,
    action_id: String,
    revision: String,
    #[serde(default)]
    scheduled: bool,
}

impl IdentityAction {
    fn automatic(&self) -> bool {
        self.on_load || self.every_minutes.is_some() || self.scheduled_at.is_some()
    }
}

impl Store {
    pub fn save_action(
        &self,
        id: &str,
        action_id: Option<&str>,
        draft: ActionDraft,
    ) -> Result<IdentityAction, String> {
        let name = draft.name.trim();
        let prompt = draft.prompt.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err("Enter an action name of 1–80 characters".into());
        }
        if prompt.is_empty() || prompt.len() > 16 * 1024 {
            return Err("Enter an action prompt of 1–16 KB (at least one character)".into());
        }
        if draft
            .every_minutes
            .is_some_and(|m| !(1..=10_080).contains(&m))
        {
            return Err("Enter an interval of 1–10,080 minutes".into());
        }
        if draft.every_minutes.is_some() && draft.scheduled_at.is_some() {
            return Err("Choose a one-time schedule or a repeating interval, not both".into());
        }
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let existing = action_id
            .map(|id| {
                def.actions
                    .iter_mut()
                    .find(|action| action.id == id)
                    .ok_or("Identity action not found")
            })
            .transpose()?;
        if self.agent
            && (draft.on_load
                || draft.every_minutes.is_some()
                || draft.scheduled_at.is_some()
                || existing.as_ref().is_some_and(|action| action.automatic()))
        {
            return Err("Only the user can enable or change an automatic Identity action".into());
        }
        let now = now_ms();
        if draft
            .scheduled_at
            .is_some_and(|at| !(now + 1..=MAX_SCHEDULED_AT).contains(&at))
        {
            return Err("Choose a valid future date for the one-time schedule".into());
        }
        let revision = format!("{:032x}", rand::random::<u128>());
        let action = IdentityAction {
            id: action_id.map_or_else(|| revision.clone(), str::to_owned),
            revision,
            name: name.into(),
            prompt: prompt.into(),
            on_load: draft.on_load,
            every_minutes: draft.every_minutes,
            scheduled_at: draft.scheduled_at,
        };
        if let Some(existing) = existing {
            *existing = action.clone();
        } else {
            if def.actions.len() >= 32 {
                return Err("An Identity can have at most 32 actions".into());
            }
            def.actions.push(action.clone());
        }
        def.updated = now;
        self.write_def(&dir, &mut def)?;
        Ok(action)
    }

    pub fn remove_action(&self, id: &str, action_id: &str) -> Result<(), String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let index = def
            .actions
            .iter()
            .position(|action| action.id == action_id)
            .ok_or("Identity action not found")?;
        if self.agent && def.actions[index].automatic() {
            return Err("Only the user can remove an automatic Identity action".into());
        }
        def.actions.remove(index);
        def.updated = now_ms();
        self.write_def(&dir, &mut def)
    }

    /// Validate a saved prompt and report whether this send attempt consumed a one-time date.
    pub fn check_action_run(&self, run: &ActionRun, text: &str) -> Result<bool, String> {
        let _guard = self.guard();
        let _write_lock = run.scheduled.then(|| self.lock_defs()).transpose()?;
        let dir = self.identity_dir(&run.identity_id)?;
        let mut def = Self::read_def(&dir)?;
        let action = def
            .actions
            .iter_mut()
            .find(|a| a.id == run.action_id && a.revision == run.revision && a.prompt == text)
            .ok_or("The Identity action changed. It was not sent.")?;
        if !run.scheduled {
            return Ok(false);
        }
        if action.scheduled_at.is_none_or(|at| at > now_ms()) {
            return Err(
                "The one-time Identity action is no longer scheduled or not due yet".into(),
            );
        }
        // Consume before the send, even if dispatch ultimately fails. Keep the revision and
        // Identity metadata intact: this isn't an edit to the prompt or its other triggers.
        action.scheduled_at = None;
        Self::persist_def(&dir, &def)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
