//! What a new session keeps from the one it was started from. Only choices the user made for that
//! session travel; conversation, goals, todo items and "always allow" grants never do.
use crate::agent::Agent;
use crate::agent::modes::{State, switch::Saved};
use crate::storage::session::Session;
use anyhow::Result;
use std::path::PathBuf;

#[derive(Debug, Default, Clone)]
pub struct SessionSetup {
    /// The session's own model and reasoning choice. `None` follows the configured default.
    model: Option<Saved>,
    additional_dirs: Vec<PathBuf>,
}

impl SessionSetup {
    /// The model and reasoning level chosen in `source` and, with `keep_folders`, the folders it was
    /// given access to beyond the project.
    #[must_use]
    pub fn of(source: &Session, keep_folders: bool) -> Self {
        Self {
            model: State::restore(&source.control_state()).switch,
            additional_dirs: if keep_folders {
                source.additional_dirs().to_vec()
            } else {
                Vec::new()
            },
        }
    }

    /// The model id the new session starts with, when it does not follow the configured default.
    #[must_use]
    pub fn model_name(&self) -> Option<&str> {
        self.model
            .as_ref()
            .map(|saved| saved.selection.model.as_str())
    }

    /// Record the setup in `session`, which must not be active yet: a session swap reads the
    /// folders while preparing the workspace and the model while restoring session state.
    ///
    /// # Errors
    /// Returns journal write errors.
    pub fn install(self, session: &mut Session) -> Result<()> {
        if !self.additional_dirs.is_empty() {
            session.set_additional_dirs(&self.additional_dirs)?;
        }
        if self.model.is_some() {
            let control = session.control_state();
            let mut modes = State::restore(&control);
            modes.switch = self.model;
            session.set_control_state(modes.persisted(&control))?;
        }
        Ok(())
    }
}

impl Agent<'_> {
    /// Setup for a session started from this one. A fresh start in the same work keeps the added
    /// folders too; an unrelated new session keeps only the model.
    #[must_use]
    pub fn setup_for_new_session(&self, keep_folders: bool) -> SessionSetup {
        SessionSetup::of(self.session(), keep_folders)
    }
}
