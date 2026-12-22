//! `shell.undo_snapshot`: copy the project before a shell command that may change files and
//! record what the command changed as checkpoint entries, so `/undo` restores them.
use super::*;
use crate::storage::checkpoint::ShellCoverage;

impl Agent<'_> {
    fn shell_undo(&self) -> Option<std::sync::Arc<crate::storage::checkpoint::Checkpoints>> {
        (!self.hermetic && self.config.shell.undo_snapshot)
            .then(|| self.checkpoints.clone())
            .flatten()
    }

    /// Before a reply's calls run: take the turn's pre-image when one of them is a shell command
    /// that may change files. Says once per turn why a pre-image could not be taken.
    pub(super) fn snapshot_before_shell(&mut self, calls: &[ToolCall], ui: &mut dyn Ui) {
        let opaque = |call: &ToolCall| {
            call.name == "bash"
                && call.arguments["command"]
                    .as_str()
                    .is_some_and(crate::agent::safety::approval::opaque_shell_effect)
        };
        let Some(checkpoints) = self.shell_undo() else {
            return;
        };
        if !calls.iter().any(opaque) {
            return;
        }
        if let ShellCoverage::Unavailable(reason) = checkpoints.snapshot_for_shell()
            && !self.step_checks.once.shell_undo_unavailable_noted
        {
            self.step_checks.once.shell_undo_unavailable_noted = true;
            ui.diagnostic(&format!(
                "Shell undo: no copy of the project was taken this turn ({reason}); shell changes stay outside /undo."
            ));
        }
    }

    /// Right before one call runs: note the project's state when it is a shell command that may
    /// change files, so its result can name the files it changed. Returns whether
    /// [`Self::finish_shell_changes`] must follow the call.
    pub(super) fn begin_shell_changes(&mut self, call: &ToolCall, ui: &mut dyn Ui) -> bool {
        let opaque = call.name == "bash"
            && call.arguments["command"]
                .as_str()
                .is_some_and(crate::agent::safety::approval::opaque_shell_effect);
        if !opaque {
            return false;
        }
        let Some(checkpoints) = self.shell_undo() else {
            return false;
        };
        if let Err(error) = checkpoints.begin_shell_command() {
            ui.diagnostic(&format!(
                "Shell changes: this command's files cannot be listed: {error:#}"
            ));
        }
        true
    }

    /// After a shell command: record its changes for `/undo` and return the files that changed
    /// while it ran.
    pub(super) fn finish_shell_changes(&mut self, ui: &mut dyn Ui) -> Vec<std::path::PathBuf> {
        let Some(checkpoints) = self.shell_undo() else {
            return Vec::new();
        };
        let root = self.workspace.root();
        match checkpoints.finish_shell_command() {
            Ok(paths) => paths.iter().map(|rel| root.join(rel)).collect(),
            Err(error) => {
                report_unrecorded(ui, &error);
                Vec::new()
            }
        }
    }

    /// When the turn ends: files background shell work changed since the last command join the
    /// turn's checkpoint. A failure leaves them outside `/undo` and says so.
    pub(in crate::agent) fn record_shell_changes(&mut self, ui: &mut dyn Ui) {
        if let Some(checkpoints) = self.shell_undo()
            && let Err(error) = checkpoints.record_shell_changes()
        {
            report_unrecorded(ui, &error);
        }
    }
}

fn report_unrecorded(ui: &mut dyn Ui, error: &anyhow::Error) {
    ui.diagnostic(&format!(
        "Shell undo: changes of this command were not recorded and stay outside /undo: {error:#}"
    ));
}
