//! Saved prompts run in the active Desktop chat, with that chat's ordinary approvals.
use super::{Store, now_ms};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdentityAction {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub prompt: String,
    pub on_load: bool,
    pub every_minutes: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionDraft {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub on_load: bool,
    pub every_minutes: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionRun {
    pub identity_id: String,
    action_id: String,
    revision: String,
}

impl IdentityAction {
    fn automatic(&self) -> bool {
        self.on_load || self.every_minutes.is_some()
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
        let _guard = self.guard();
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
                || existing.as_ref().is_some_and(|action| action.automatic()))
        {
            return Err("Only the user can enable or change an automatic Identity action".into());
        }
        let revision = format!("{:032x}", rand::random::<u128>());
        let action = IdentityAction {
            id: action_id.map_or_else(|| revision.clone(), str::to_owned),
            revision,
            name: name.into(),
            prompt: prompt.into(),
            on_load: draft.on_load,
            every_minutes: draft.every_minutes,
        };
        if let Some(existing) = existing {
            *existing = action.clone();
        } else {
            if def.actions.len() >= 32 {
                return Err("An Identity can have at most 32 actions".into());
            }
            def.actions.push(action.clone());
        }
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        Ok(action)
    }

    pub fn remove_action(&self, id: &str, action_id: &str) -> Result<(), String> {
        let _guard = self.guard();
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

    pub fn check_action_run(&self, run: ActionRun, text: &str) -> Result<(), String> {
        let _guard = self.guard();
        let def = Self::read_def(&self.identity_dir(&run.identity_id)?)?;
        if def
            .actions
            .iter()
            .any(|a| a.id == run.action_id && a.revision == run.revision && a.prompt == text)
        {
            Ok(())
        } else {
            Err("The Identity action changed. It was not sent.".into())
        }
    }
}
